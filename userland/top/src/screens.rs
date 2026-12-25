//! top(1) §4: the screens of `h`, `f`, and `Z`, which take the place of the tasks.
use super::{
    columns::FIELDS,
    line::{Line, Look},
    window::{Window, HEAD, MESSAGE, SUMMARY, TASK},
    Options,
};
use bu_screen::Key;

fn on(state: bool) -> &'static str {
    if state {
        "On"
    } else {
        "Off"
    }
}

/// A row of plain text, in which each ~ turns a stronger look on or off.
fn row(o: &Options, text: &str, width: usize) -> Line {
    let mut line = Line::new(width);
    for (i, part) in text.split('~').enumerate() {
        let look = if i % 2 == 1 {
            o.plain_strong()
        } else {
            Look::default()
        };
        line.put(look, part);
    }
    line
}

const KEYS: [&str; 19] = [
    "  ~l t m~      Load, processors, and memory: as text, bars, blocks, or not at all",
    "  ~1~          Each processor, or all in one (2 and 3, by memory node, are missing)",
    "  ~4 ! 5~      Processors side by side, added up, and by the kind of core",
    "  ~I 0 B Z~    Share of one processor or of all, zeros, bold text, and colors",
    "  ~e E ^E~     Units of memory for tasks and for the summary, and of time",
    "  ~f X~        Choose, move, and sort by fields, and widen some of them",
    "  ~M N P T~  . Sort by memory, PID, processor use, or time",
    "  ~< > R~    . Sort by the field to the left or right, or the other way round",
    "  ~J j x y~  . Align numbers and text, and mark the sorted field and what runs",
    "  ~z b~      . Show colors, and mark with bold text or in reverse",
    "  ~c i S H~  . Command lines, no idle tasks, time of children, and threads",
    "  ~u U o O~  . Show the tasks of a user, or those that a filter accepts",
    "  ~n ^O =~   . Show at most so many tasks, list the filters, or show all again",
    "  ~V v F~    . Show a tree, hide the children of the first task, or show it alone",
    "  ~L & C~    . Find text, find it again, and tell where the window is",
    "  ~k r ^R d~   Signal a task, set its nice value or its group's, and the delay",
    "  ~^K ^N ^G~   Command line, environment, and control groups of the first task",
    "  ~^U ^P ^L~   Its other groups, its namespaces, and the last messages",
    "  ~Y W q~      Look at files of a process, write the settings, and quit",
];
/// The row of commands that secure mode refuses.
const REFUSED: usize = 15;

const WINDOWS: [&str; 21] = [
    "",
    "Four windows each have fields, an order, filters, and colors of their own. The",
    "summary and your commands are for the ~current~ one. It is the only one in view",
    "until ~A~ shows all four, which then share the rows evenly.",
    "",
    "  ~A~        Show one window, or all",
    "  ~g~        Choose the current window by its number, from 1 to 4",
    "",
    "While all are in view:",
    "  ~a w~      Go to the next window, or to the one before",
    "  ~G~        Rename the current window",
    "  ~-~        Hide the tasks of the current window, or show them",
    "  ~_~        Hide the windows in view, and show those that are hidden",
    "  ~= +~      Show the current window, or all, from the top and without filters",
    "",
    "While its tasks are hidden, a window refuses the commands that are for tasks,",
    "which the first page marks with a dot. A window with fewer tasks, by ~n~ or ~i~,",
    "leaves its rows to the windows below it.",
    "",
    "~a~, ~w~, and the numbers from 1 to 4 also change the current window here.",
    "~Enter~, ~q~, and ~Esc~ go back to the tasks.",
];

impl Options {
    pub(super) fn help(&self, second: bool, width: usize, height: usize) -> Vec<Vec<u8>> {
        let mut lines = Vec::new();
        if second {
            let mut line = row(
                self,
                "Help for ~Windows / Field Groups~ - \"Current Window\" = ",
                width,
            );
            line.put(self.reversed(HEAD), [b" ", &*self.label(), b" "].concat());
            lines.push(line);
            lines.extend(WINDOWS.iter().map(|text| row(self, text, width)));
        } else {
            let version = bu_diag::version_line("top", env!("CARGO_PKG_VERSION"));
            let title = format!("Help for ~Interactive Commands~ - {version}");
            lines.push(row(self, &title, width));
            let mut line = row(self, "Window ", width);
            let (plain, strong) = (Look::default(), self.plain_strong());
            let delay = format!("{:.1} secs", self.delay.as_secs_f64());
            line.put(self.reversed(HEAD), self.label())
                .put(plain, ": Cumulative mode ")
                .put(strong, on(self.cumulative))
                .put(plain, ".  ")
                .put(self.reversed(HEAD), "System")
                .put(plain, ": Delay ")
                .put(strong, delay)
                .put(plain, "; Secure mode ")
                .put(strong, on(self.secure))
                .put(plain, ".");
            lines.push(line);
            lines.push(Line::new(width));
            let keys = KEYS.iter().enumerate();
            lines.extend(
                keys.filter(|(i, _)| !(self.secure && *i == REFUSED))
                    .map(|(_, text)| row(self, text, width)),
            );
            lines.push(row(
                self,
                "  A dot marks the commands that need a window with its tasks in view.",
                width,
            ));
            lines.push(row(
                self,
                "~h~ or ~?~ goes on to the windows, and ~q~ or ~Esc~ back to the tasks",
                width,
            ));
        }
        // How to go on is in the last row of a short window too.
        if lines.len() > height && height > 1 {
            lines.drain(height - 1..lines.len() - 1);
        }
        lines.into_iter().map(|mut line| line.done()).collect()
    }
}

/// The screen of `f`.
#[derive(Default)]
pub(super) struct Fields {
    at: usize,
    /// The field moves with the cursor.
    moving: bool,
}
/// The rows above the fields.
const ABOVE: usize = 4;

impl Fields {
    /// Start at the field by which the window is sorted.
    pub fn new(w: &Window) -> Self {
        let at = w.fields.iter().position(|(field, _)| *field == w.order);
        Self {
            at: at.unwrap_or(0),
            moving: false,
        }
    }
    /// Whether the screen stays.
    pub fn key(&mut self, key: &Key, o: &mut Options) -> bool {
        let last = FIELDS.len() - 1;
        let to = match key {
            Key::Up => self.at.saturating_sub(1),
            Key::Down => (self.at + 1).min(last),
            Key::Home | Key::PageUp => 0,
            Key::End | Key::PageDown => last,
            Key::Right => {
                self.moving = true;
                return true;
            }
            Key::Left | Key::Enter => {
                self.moving = false;
                return true;
            }
            Key::Byte(b'd' | b' ') => {
                let field = &mut o.fields[self.at];
                field.1 = !field.1;
                o.home();
                return true;
            }
            Key::Byte(b's') => {
                let field = o.fields[self.at].0;
                o.sort_by(field);
                return true;
            }
            Key::Byte(b @ (b'a' | b'w')) => {
                o.go(if *b == b'a' { 1 } else { 3 });
                *self = Self::new(o);
                return true;
            }
            Key::Byte(b'q') | Key::Escape => return false,
            _ => return true,
        };
        if self.moving {
            let field = o.fields.remove(self.at);
            o.fields.insert(to, field);
        }
        self.at = to;
        true
    }
    pub fn draw(&self, o: &Options, width: usize, height: usize) -> Vec<Vec<u8>> {
        let mut title = row(o, "~Fields~ for window ~", width);
        title
            .put(o.plain_strong(), o.label())
            .put(Look::default(), ", which is sorted by ")
            .put(o.reversed(HEAD), FIELDS[o.order].name);
        let mut out = vec![
            title,
            row(
                o,
                "   ~Up~ and ~Down~ go to a field. ~Right~ picks it up to move, and ~Left~ puts it down.",
                width,
            ),
            row(
                o,
                "   ~d~ or ~Space~ shows or hides it, ~s~ sorts by it, and ~q~ or ~Esc~ goes back.",
                width,
            ),
            Line::new(width),
        ];
        // As many columns of fields as it takes, each with room for a name.
        let rows = height.saturating_sub(ABOVE).max(1);
        let each = (width / FIELDS.len().div_ceil(rows)).min(33);
        if each < 11 {
            out.push(row(
                o,
                "The window is too small for the names of the fields.",
                width,
            ));
            return out.into_iter().map(|mut line| line.done()).collect();
        }
        for at in 0..rows {
            let mut line = Line::new(width);
            for (i, &(field, shown)) in o.fields.iter().enumerate().skip(at).step_by(rows) {
                let picked = i == self.at;
                let name = if picked {
                    o.reversed(HEAD)
                } else if shown {
                    o.plain_strong()
                } else {
                    Look::default()
                };
                let field = &FIELDS[field];
                let gap = if picked && self.moving {
                    name
                } else {
                    Look::default()
                };
                let start = i / rows * each;
                line.space(Look::default(), start - line.used())
                    .put(Look::default(), if shown { "*" } else { " " })
                    .put(gap, " ")
                    .put(name, field.name);
                line.space(Look::default(), start + ABOVE + 7 - line.used());
                let text = format!("= {}", field.about);
                let room = each.saturating_sub(12);
                line.put(Look::default(), super::line::cells(text.as_bytes(), room).0);
            }
            out.push(line);
        }
        out.into_iter().map(|mut line| line.done()).collect()
    }
}

/// What `Z` changes in a window.
type Colors = ([u8; 4], bool, bool, bool);
fn colors(w: &Window) -> Colors {
    (w.colors, w.color, w.no_bold, w.emphasis)
}
/// The screen of `Z`.
pub(super) struct Palette {
    part: usize,
    /// The number of the last color that the terminal has.
    last: u8,
    before: Colors,
}
impl Default for Palette {
    fn default() -> Self {
        Self {
            part: TASK,
            last: 7,
            before: Colors::default(),
        }
    }
}
impl Palette {
    /// The colors are shown while they are chosen.
    pub fn new(w: &mut Window) -> Self {
        let before = colors(w);
        w.color = true;
        let term = std::env::var("TERM")
            .ok()
            .and_then(|t| bu_screen::entry(&t));
        let last = term.map_or(7, |t| (t.colors.max(8) - 1).min(255) as u8);
        Self {
            part: TASK,
            last,
            before,
        }
    }
    /// Whether the screen stays.
    pub fn key(&mut self, key: &Key, o: &mut Options) -> bool {
        let part = self.part;
        match key {
            Key::Byte(b'S') => self.part = SUMMARY,
            Key::Byte(b'M') => self.part = MESSAGE,
            Key::Byte(b'H') => self.part = HEAD,
            Key::Byte(b'T') => self.part = TASK,
            Key::Byte(n @ b'0'..=b'7') => o.colors[part] = n - b'0',
            Key::Up if o.colors[part] >= self.last => o.colors[part] = 0,
            Key::Up => o.colors[part] += 1,
            Key::Down => o.colors[part] = o.colors[part].checked_sub(1).unwrap_or(self.last),
            Key::Byte(b'B') => o.no_bold = !o.no_bold,
            Key::Byte(b'b') => o.emphasis = !o.emphasis,
            Key::Byte(b'z') => o.color = !o.color,
            Key::Byte(b @ (b'a' | b'w')) => {
                o.go(if *b == b'a' { 1 } else { 3 });
                *self = Self::new(o);
            }
            Key::Enter => return false,
            Key::Byte(b'q') | Key::Escape => {
                (o.colors, o.color, o.no_bold, o.emphasis) = self.before;
                return false;
            }
            _ => (),
        }
        true
    }
    pub fn draw(&self, o: &Options, width: usize, height: usize) -> Vec<Vec<u8>> {
        let plain = Look::default();
        let (text, number) = (o.colored(SUMMARY), o.plain_strong());
        let line = |parts: &[(Look, &str)]| {
            let mut line = Line::new(width);
            for (look, text) in parts {
                line.put(*look, text);
            }
            line
        };
        let color = |n: u8| Look {
            color: Some(n),
            ..number
        };
        let part = ["S", "M", "H", "T"][self.part];
        let now = o.colors[self.part];
        let mut title = row(o, "Colors of the ~current window~: ", width);
        title.put(o.reversed(HEAD), [b" ", &*o.label(), b" "].concat());
        let mut end = row(o, "   ~q~ or ~Esc~ leaves the colors of window ", width);
        end.put(number, o.label()).put(plain, " as they were");
        let mut lines = vec![
            title,
            line(&[]),
            line(&[
                (text, "   Tasks:"),
                (number, "  12 "),
                (text, "total,"),
                (number, "   1 "),
                (text, "running"),
            ]),
            line(&[
                (text, "   %Cpu(s):"),
                (number, " 25.0 "),
                (text, "us,"),
                (number, " 75.0 "),
                (text, "id"),
            ]),
            line(&[
                (plain, "   "),
                (o.reversed(MESSAGE), " A message "),
                (plain, "  "),
                (o.asking(), "A question"),
                (plain, " and its answer"),
            ]),
            line(&[
                (plain, "   "),
                (o.reversed(HEAD), "    PID S  %CPU COMMAND          "),
            ]),
            line(&[(plain, "   "), (o.colored(TASK), "    101 S   0.0 a task that sleeps")]),
            line(&[(plain, "   "), (o.marked(), "    102 R  25.0 a task that runs")]),
            line(&[]),
            row(
                o,
                &format!(
                    "   ~B~ bold text ({}),  ~b~ bold and not reverse marks ({}),  ~z~ colors ({})",
                    on(!o.no_bold),
                    on(o.emphasis),
                    on(o.color)
                ),
                width,
            ),
            line(&[]),
            {
                let mut line = row(o, "1) Choose a part by its letter. Now it is ", width);
                line.put(o.reversed(self.part), format!(" {part} "));
                line
            },
            row(o, "   ~S~ summary, ~M~ messages and questions, ~H~ column heads, ~T~ tasks", width),
            {
                let mut line = row(
                    o,
                    "2) Choose its color by a number, or with ~Up~ and ~Down~. Now it is ",
                    width,
                );
                line.put(o.reversed(self.part), format!(" {now} "));
                line
            },
            line(&[
                (color(0), "   0 black"),
                (color(1), "   1 red    "),
                (color(2), "   2 green"),
                (color(3), "   3 yellow"),
            ]),
            line(&[
                (color(4), "   4 blue "),
                (color(5), "   5 magenta"),
                (color(6), "   6 cyan "),
                (color(7), "   7 white"),
            ]),
            row(o, "3) Then go on:", width),
            end,
            row(
                o,
                "   ~a~ and ~w~ keep them and go to another window, and ~Enter~ keeps them and ends",
                width,
            ),
        ];
        if lines.len() > height && height > 1 {
            lines.drain(height - 1..lines.len() - 1);
        }
        lines.into_iter().map(|mut line| line.done()).collect()
    }
}
