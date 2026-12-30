//! Boxes that show a text: messages, files, and the output of programs.
use crate::{
    config::Part,
    options::{Common, Flag},
    text::{Line, Text},
    view::{Buttons, End, Needs, Pane, Scroll, Set, View, Widget},
};
use bu_boxes::{
    feed::{self, Feed},
    Area, Field, Grid, Key,
};
use std::{
    collections::VecDeque,
    fs::File as Opened,
    io::{self, Read, Seek, SeekFrom},
    time::Duration,
};

/// msgbox, yesno, and infobox.
pub struct Message {
    pub pane: Pane,
    name: &'static str,
}

impl Message {
    pub fn new(common: &Common, text: &[u8], height: i64, width: i64, set: Set) -> Self {
        Self {
            pane: Pane::new(common, text, height, width, set),
            name: if set == Set::YesNo { "yesno" } else { "msgbox" },
        }
    }
}

/// Keys that choose a button, in all boxes that have nothing else to do with them.
pub fn press_button(pane: &mut Pane, key: &Key) -> Option<End> {
    let buttons = &mut pane.buttons;
    match key {
        Key::Byte(b'\t') | Key::Right => buttons.step(true),
        Key::Modified(tab, 1) if **tab == Key::Byte(b'\t') => buttons.step(false),
        Key::Left => buttons.step(false),
        key => {
            let letter = |buttons: &mut Buttons| {
                let button = buttons.of_letter(key)?;
                Some(buttons.choose(button))
            };
            return buttons.pressed(key).or_else(|| letter(buttons));
        }
    }
    None
}

pub fn click_button(pane: &mut Pane, row: usize, column: usize) -> Option<End> {
    let button = pane.buttons.of_place(row, column)?;
    Some(pane.buttons.choose(button))
}

impl Widget for Message {
    fn name(&self) -> &'static str {
        self.name
    }

    fn arrange(&mut self, view: &View) {
        let buttons = &self.pane.buttons;
        let (rows, columns) = match (buttons.len(), self.name) {
            (0, _) => (2, 16),
            (_, "yesno") => (4, 29.max(buttons.columns() + 8)),
            _ => (4, 16.max(buttons.columns() + 8)),
        };
        let snug = self.name != "yesno";
        self.pane.arrange(
            view,
            Needs {
                rows,
                columns,
                kept: rows,
                snug,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        let pane = &mut self.pane;
        pane.draw(view, grid);
        let area = pane.area;
        if pane.lines.len() > pane.text_rows && area.rows > 3 && pane.buttons.len() > 0 {
            let scroll = Scroll {
                top: pane.top,
                seen: pane.text_rows,
                all: pane.lines.len(),
            };
            let row = area.bottom().saturating_sub(3);
            let left = area.right().saturating_sub(6).max(area.left + 1);
            scroll.draw_percent(view, grid, row, left, area.right() - 1);
        }
        pane.draw_buttons(view, grid, true, true);
        if pane.buttons.len() == 0 {
            grid.cursor = (
                area.bottom().saturating_sub(1),
                area.right().saturating_sub(1),
            );
            grid.cursor_shown = true;
        }
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        let pane = &mut self.pane;
        let rows = pane.text_rows.max(1);
        let top = match key {
            Key::Up => pane.top.saturating_sub(1),
            Key::Down => pane.top + 1,
            Key::PageUp => pane.top.saturating_sub(rows),
            Key::PageDown => pane.top + rows,
            Key::Home => 0,
            Key::End => usize::MAX,
            key => return press_button(pane, key),
        };
        pane.scroll_to(top);
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        click_button(&mut self.pane, row, column)
    }
}

/// textbox: a file that can be scrolled and searched.
pub struct File {
    pane: Pane,
    name: &'static str,
    lines: Vec<Line>,
    /// Where each line ends in the file.
    ends: Vec<usize>,
    top: usize,
    first: usize,
    /// The columns of its longest line.
    longest: usize,
    /// What the box for a search has, and the last search.
    asked: Option<(Field, bool)>,
    search: String,
    title: Option<&'static str>,
}

impl File {
    pub fn new(common: &Common, text: &[u8], height: i64, width: i64) -> Self {
        // The tab stops of the terminal count from the frame.
        let tab = if common.is(Flag::TabCorrect) {
            (common.tab_len, 0)
        } else {
            (8, 1)
        };
        let lines = Text::of_lines(text, common.color_mode >= 2, tab).0;
        let mut end = 0;
        let ends = text.split(|b| *b == b'\n').map(|line| {
            end += line.len() + 1;
            end
        });
        Self {
            pane: Pane::new(common, b"", height, width, Set::Exit),
            name: "textbox",
            longest: lines.iter().map(Line::width).max().unwrap_or(0),
            lines,
            ends: ends.collect(),
            top: 0,
            first: 0,
            asked: None,
            search: String::new(),
            title: None,
        }
    }

    /// The file of `--hfile`, over the box that is there.
    pub fn for_help(text: &[u8], common: &Common) -> Self {
        let mut file = Self::new(common, text, 0, 0);
        file.name = "help";
        file.title = Some("HELP");
        file
    }

    fn rows(&self) -> usize {
        self.pane.area.rows.saturating_sub(4)
    }

    fn scroll_to(&mut self, top: usize) {
        self.top = top.min(self.lines.len().saturating_sub(self.rows()));
    }

    /// Go to the next line, or the one before, that has the text of the search.
    fn find(&mut self, forward: bool) {
        let has = |i: &usize| self.lines[*i].find(&self.search);
        let found = match forward {
            true => (self.top + 1..self.lines.len()).find(has),
            false => (0..self.top).rfind(has),
        };
        if let Some(line) = found.filter(|_| !self.search.is_empty()) {
            // The line that was found comes first, even where few follow it.
            self.top = line.min(self.lines.len().saturating_sub(1));
        }
    }

    fn draw_search(&self, view: &View, grid: &mut Grid) {
        let Some((field, _)) = &self.asked else {
            return;
        };
        let around = self.pane.area;
        let columns = 30.min(around.columns);
        let area = Area::new(
            around.top + (around.rows.saturating_sub(1) / 2).saturating_sub(2),
            around.left + (around.columns - columns) / 2,
            3.min(around.rows),
            columns,
        );
        let style = view.style(Part::SearchBox);
        view.draw_shadow(grid, area, 2, true);
        grid.fill(area, style);
        view.frame(grid, area, Part::SearchBoxBorder, Part::SearchBoxBorder2);
        let title = view.style(Part::SearchBoxTitle);
        grid.put(
            area.top,
            area.left + (columns.saturating_sub(6) / 2).max(1),
            title,
            "Search",
        );
        let inside = area.inside();
        let at = field.cursor_column(None);
        let first = first_seen(field, 0, inside.columns, None);
        let before: usize = field.columns(None).take(first).sum();
        let text = field.shown(first, inside.columns, None);
        grid.put_within(inside.top, inside.left, inside.right(), style, &text);
        grid.cursor = (inside.top, inside.left + at - before);
        grid.cursor_shown = true;
    }
}

/// From which character on a field is seen, so that its cursor is.
pub fn first_seen(field: &Field, first: usize, room: usize, mark: Option<&str>) -> usize {
    let widths: Vec<usize> = field.columns(mark).collect();
    let mut first = first.min(field.position());
    let mut used: usize = widths[first..field.position()].iter().sum();
    while used >= room.max(1) && first < field.position() {
        used -= widths[first];
        first += 1;
    }
    first
}

/// Keys that edit a line. False for what is no such key.
pub fn edit(field: &mut Field, key: &Key, most: usize) -> bool {
    let room = |field: &Field| most.saturating_sub(field.bytes().len());
    match key {
        Key::Left | Key::Byte(2) => field.left(),
        Key::Right | Key::Byte(6) => field.right(),
        Key::Home | Key::Byte(1) => field.home(),
        Key::End | Key::Byte(5) => field.end(),
        Key::Backspace | Key::Byte(8) => {
            field.backspace();
        }
        Key::Delete => {
            field.delete();
        }
        Key::Byte(21) => field.clear(),
        // What a terminal pastes is one line here.
        Key::Paste(text) => {
            let line: Vec<_> = text.iter().copied().filter(|b| *b >= 32).collect();
            if line.len() <= room(field) {
                field.insert(&line);
            }
        }
        Key::Byte(byte) if *byte >= 32 => field.type_byte(*byte, room(field)),
        _ => return false,
    }
    true
}

impl Widget for File {
    fn name(&self) -> &'static str {
        self.name
    }

    fn arrange(&mut self, view: &View) {
        let own = Line::one(&view.common.title, view.common).width();
        let title = self.title.map_or(own, str::len);
        self.pane.arrange(
            view,
            Needs {
                rows: self.lines.len() + 4,
                columns: (self.longest + 4).max(title + 4),
                kept: 4,
                snug: true,
            },
        );
        self.scroll_to(self.top);
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        let area = self.pane.area;
        self.pane.draw(view, grid);
        if let Some(title) = self.title {
            let left = area.left + (area.columns.saturating_sub(title.len()) / 2).max(2) - 1;
            grid.put(area.top, left, view.style(Part::Title), title);
        }
        let style = view.style(Part::Dialog);
        let end = area.right().saturating_sub(2);
        for (i, line) in self
            .lines
            .iter()
            .skip(self.top)
            .take(self.rows())
            .enumerate()
        {
            line.behind_column(self.first)
                .draw(grid, area.top + 1 + i, area.left + 2, end, style);
        }
        let scroll = Scroll {
            top: self.top,
            seen: self.rows(),
            all: self.lines.len(),
        };
        let frame = Area::new(
            area.top,
            area.left,
            area.rows.saturating_sub(2),
            area.columns,
        );
        // The percentage is that of the bytes.
        let last = (self.top + self.rows()).min(self.ends.len());
        let bytes = last.checked_sub(1).map_or(0, |last| self.ends[last]);
        let percent = bytes * 100 / self.ends.last().copied().unwrap_or(1).max(1);
        scroll.draw_with(view, grid, frame, 5, percent);
        let inside = Area::new(
            area.top + 1,
            area.left + 2,
            self.rows(),
            area.columns.saturating_sub(3),
        );
        scroll.draw_bar(view, grid, inside);
        self.pane.draw_buttons(view, grid, true, true);
        self.draw_search(view, grid);
    }

    fn takes_escape(&self) -> bool {
        self.asked.is_some()
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        if let Some((field, forward)) = &mut self.asked {
            match key {
                Key::Escape => self.asked = None,
                Key::Enter => {
                    let forward = *forward;
                    self.search = String::from_utf8_lossy(&field.bytes()).into_owned();
                    self.asked = None;
                    self.find(forward);
                }
                key => {
                    edit(field, key, 2048);
                }
            }
            return None;
        }
        let rows = self.rows().max(1);
        let top = match key {
            Key::Up | Key::Byte(b'k' | b'K' | 16) => self.top.saturating_sub(1),
            Key::Down | Key::Byte(b'j' | b'J' | 14) => self.top + 1,
            Key::PageUp | Key::Byte(b'b' | b'B') => self.top.saturating_sub(rows),
            Key::PageDown | Key::Byte(b' ') => self.top + rows,
            Key::Home | Key::Byte(b'g') => 0,
            Key::End | Key::Byte(b'G') => usize::MAX,
            Key::Byte(b'/') | Key::Byte(b'?') => {
                self.asked = Some((Field::default(), *key == Key::Byte(b'/')));
                return None;
            }
            // Before the first search, they turn pages, as the page says.
            Key::Byte(b'n' | b'N') if self.search.is_empty() => self.top + rows,
            Key::Byte(b'n' | b'N') => {
                self.find(*key == Key::Byte(b'n'));
                return None;
            }
            Key::Left | Key::Byte(b'h' | b'H') => {
                self.first = self.first.saturating_sub(1);
                return None;
            }
            Key::Right | Key::Byte(b'l' | b'L') => {
                let room = self.pane.area.columns.saturating_sub(4);
                self.first = (self.first + 1).min(self.longest.saturating_sub(room));
                return None;
            }
            Key::Byte(b'0') => {
                self.first = 0;
                return None;
            }
            key => return press_button(&mut self.pane, key),
        };
        self.scroll_to(top);
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        click_button(&mut self.pane, row, column)
    }
}

/// The last lines of what goes on, for tailbox and the output of programs.
struct Last {
    lines: VecDeque<Vec<u8>>,
    /// The last line has no end yet.
    open: bool,
}

/// More lines than a screen has.
const KEPT: usize = 1000;

impl Last {
    fn new() -> Self {
        Self {
            lines: VecDeque::new(),
            open: false,
        }
    }

    fn add(&mut self, text: &[u8]) {
        for part in text.split_inclusive(|&b| b == b'\n') {
            let line = part.strip_suffix(b"\n");
            let bytes = line.unwrap_or(part);
            match self.lines.back_mut().filter(|_| self.open) {
                Some(last) if last.len() < 1 << 16 => last.extend(bytes),
                Some(_) => {}
                None => self.lines.push_back(bytes.to_vec()),
            }
            self.open = line.is_none();
            if self.lines.len() > KEPT {
                self.lines.pop_front();
            }
        }
    }

    /// Draw as many as there is room for. Behind the last line can be an empty row.
    fn draw(&self, view: &View, grid: &mut Grid, area: Area, first: usize, end: usize) {
        let skipped = (self.lines.len() + end).saturating_sub(area.rows);
        let colors = view.common.color_mode >= 2;
        for (i, line) in self.lines.iter().skip(skipped).enumerate() {
            let text = Text::of_lines(line, colors, (8, 1));
            let (row, style) = (area.top + i, view.style(Part::Dialog));
            text.0[0]
                .behind_column(first)
                .draw(grid, row, area.left, area.right(), style);
        }
    }
}

/// tailbox and tailboxbg.
pub struct Tail {
    pane: Pane,
    file: Opened,
    last: Last,
    first: usize,
    /// Where the file was read up to.
    end: u64,
}

impl Tail {
    pub fn new(common: &Common, file: Opened, size: (i64, i64), set: Set) -> io::Result<Self> {
        let mut tail = Self {
            pane: Pane::new(common, b"", size.0, size.1, set),
            file,
            last: Last::new(),
            first: 0,
            end: 0,
        };
        // A long file has more than a screen in its last part.
        let long = tail.file.seek(SeekFrom::End(0))?;
        tail.end = long.saturating_sub(1 << 18);
        tail.follow()?;
        if long > 1 << 18 {
            // Its first line may have no start.
            tail.last.lines.pop_front();
        }
        Ok(tail)
    }

    /// The rows of the box that show no text.
    fn kept(&self) -> usize {
        if self.pane.buttons.len() > 0 {
            4
        } else {
            2
        }
    }

    fn follow(&mut self) -> io::Result<bool> {
        let long = self.file.metadata()?.len();
        if long < self.end {
            // It was written anew.
            self.last = Last::new();
            self.end = 0;
        }
        self.file.seek(SeekFrom::Start(self.end))?;
        let mut text = Vec::new();
        self.file.by_ref().take(1 << 20).read_to_end(&mut text)?;
        self.end += text.len() as u64;
        self.last.add(&text);
        Ok(!text.is_empty())
    }

    pub fn pace(&self) -> Option<Duration> {
        Some(Duration::from_millis(200))
    }
}

impl Widget for Tail {
    fn name(&self) -> &'static str {
        "tailbox"
    }

    fn arrange(&mut self, view: &View) {
        let kept = self.kept();
        let longest = |line: &Vec<u8>| Text::of_lines(line, false, (8, 1)).0[0].width();
        let columns = self.last.lines.iter().map(longest).max().unwrap_or(0);
        self.pane.arrange(
            view,
            Needs {
                rows: self.last.lines.len() + 1 + kept,
                columns: columns + 4,
                kept,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        self.pane.draw(view, grid);
        let area = self.pane.area;
        let rows = area.rows.saturating_sub(self.kept());
        let inside = Area::new(
            area.top + 1,
            area.left + 2,
            rows,
            area.columns.saturating_sub(4),
        );
        let end = usize::from(!self.last.open);
        self.last.draw(view, grid, inside, self.first, end);
        if self.pane.buttons.len() > 0 {
            self.pane.draw_buttons(view, grid, true, false);
            // The cursor is where the file goes on.
            let row = (self.last.lines.len() + end).min(rows).max(1);
            grid.cursor = (area.top + row, inside.left);
            grid.cursor_shown = true;
        }
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        match key {
            Key::Left | Key::Byte(b'h' | b'H') => self.first = self.first.saturating_sub(1),
            Key::Right | Key::Byte(b'l' | b'L') => self.first += 1,
            Key::Byte(b'0') => self.first = 0,
            key => return press_button(&mut self.pane, key),
        }
        None
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        click_button(&mut self.pane, row, column)
    }

    fn pace(&self) -> Option<Duration> {
        Tail::pace(self)
    }

    fn tick(&mut self, _: &View) -> (bool, Option<End>) {
        (self.follow().unwrap_or(false), None)
    }
}

/// Where the lines of a job come from: another program, or the keyboard if there is none.
pub struct Source {
    feed: Option<Feed>,
    typed: Vec<u8>,
    lines: VecDeque<Vec<u8>>,
    is_over: bool,
}

impl Source {
    pub fn new(feed: Option<Feed>) -> Self {
        Self {
            feed,
            typed: Vec::new(),
            lines: VecDeque::new(),
            is_over: false,
        }
    }

    pub fn line(&mut self) -> feed::Line {
        if let Some(feed) = &self.feed {
            return feed.line(Duration::ZERO);
        }
        match self.lines.pop_front() {
            Some(line) => feed::Line::Is(line),
            None if self.is_over => feed::Line::Over,
            None => feed::Line::NotYet,
        }
    }

    /// Whether the lines are typed.
    pub fn is_typed(&self) -> bool {
        self.feed.is_none()
    }

    pub fn press(&mut self, key: &Key) {
        if self.feed.is_some() {
            return;
        }
        match key {
            Key::Byte(4) => self.is_over = true,
            Key::Byte(byte) => self.typed.push(*byte),
            Key::Enter => {
                self.typed.push(b'\n');
                self.lines.push_back(std::mem::take(&mut self.typed));
            }
            _ => {}
        }
    }
}

/// progressbox, programbox, and prgbox: what comes from standard input or from a command.
pub struct Output {
    pane: Pane,
    source: Source,
    last: Last,
    /// Whether it ends with its input, or gets a button then.
    ends: bool,
    is_over: bool,
}

impl Output {
    pub fn new(common: &Common, text: &[u8], size: (i64, i64), source: Source, ends: bool) -> Self {
        let set = if ends { Set::None } else { Set::Ok };
        Self {
            pane: Pane::new(common, text, size.0, size.1, set),
            source,
            last: Last::new(),
            ends,
            is_over: false,
        }
    }
}

impl Widget for Output {
    fn name(&self) -> &'static str {
        "progressbox"
    }

    fn arrange(&mut self, view: &View) {
        let (columns, rows) = Pane::room(view);
        self.pane.arrange(
            view,
            Needs {
                rows,
                columns,
                kept: 5,
                snug: true,
            },
        );
    }

    fn area(&self) -> Area {
        self.pane.area
    }

    fn draw(&mut self, view: &View, grid: &mut Grid) {
        let buttons = (!self.is_over).then(|| std::mem::take(&mut self.pane.buttons));
        self.pane.draw(view, grid);
        let area = self.pane.area;
        let text = self.pane.text_rows;
        let mut top = area.top + 1 + text;
        if text > 0 {
            let line = view.style(Part::Dialog);
            let across = Area::new(top, area.left + 1, 1, area.columns.saturating_sub(2));
            grid.fill_with(across, line, view.line(bu_boxes::grid::HORIZONTAL));
            top += 1;
        }
        let bottom = area
            .bottom()
            .saturating_sub(if buttons.is_some() { 1 } else { 3 });
        let inside = Area::new(
            top,
            area.left + 2,
            bottom.saturating_sub(top),
            area.columns.saturating_sub(4),
        );
        self.last.draw(view, grid, inside, 0, 0);
        match buttons {
            Some(buttons) => self.pane.buttons = buttons,
            None => self.pane.draw_buttons(view, grid, true, true),
        }
    }

    fn press(&mut self, _: &View, key: &Key) -> Option<End> {
        match self.is_over {
            true => press_button(&mut self.pane, key),
            false => {
                self.source.press(key);
                None
            }
        }
    }

    fn click(&mut self, _: &View, row: usize, column: usize) -> Option<End> {
        match self.is_over {
            true => click_button(&mut self.pane, row, column),
            false => None,
        }
    }

    fn needs_keys(&self) -> bool {
        self.is_over || self.source.is_typed()
    }

    fn pace(&self) -> Option<Duration> {
        (!self.is_over).then_some(Duration::from_millis(20))
    }

    fn tick(&mut self, _: &View) -> (bool, Option<End>) {
        // The boxes behind this one go on. Its own job is over once.
        if self.is_over {
            return (false, None);
        }
        let mut is_new = false;
        // A program that never stops leaves time for the keys.
        for _ in 0..feed::AT_ONCE {
            match self.source.line() {
                feed::Line::Is(line) => self.last.add(&line),
                feed::Line::NotYet => return (is_new, None),
                feed::Line::Over => {
                    self.is_over = true;
                    let end = End::Button(crate::options::Code::Ok);
                    return (true, self.ends.then_some(end));
                }
            }
            is_new = true;
        }
        (is_new, None)
    }
}
