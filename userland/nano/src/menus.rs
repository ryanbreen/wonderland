//! The commands, the keys that give them, and the help lines that name them.
//! Key names, labels, and their order are from the pinned nano 8.4, run as a
//! black box, and from nano(1) and nanorc(5).
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Toggle {
    Zero,
    NoHelp,
    Constant,
    SoftWrap,
    Numbers,
    Whitespace,
    Color,
    SmartHome,
    AutoIndent,
    CutToEnd,
    HardWrap,
    TabsToSpaces,
    Mouse,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Cmd {
    Help,
    Exit,
    WriteOut,
    Save,
    Insert,
    Where,
    WhereWas,
    Replace,
    Next,
    Previous,
    Cut,
    Copy,
    Paste,
    Execute,
    Justify,
    JustifyAll,
    Location,
    Count,
    GoTo,
    Undo,
    Redo,
    Mark,
    Bracket,
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
    Up,
    Down,
    ScrollUp,
    ScrollDown,
    BlockUp,
    BlockDown,
    ParagraphStart,
    ParagraphEnd,
    TopRow,
    BottomRow,
    PageUp,
    PageDown,
    FirstLine,
    LastLine,
    PreviousFile,
    NextFile,
    Tab,
    Enter,
    Backspace,
    Delete,
    ChopLeft,
    ChopRight,
    CutTillEnd,
    Indent,
    Unindent,
    Comment,
    Complete,
    Record,
    Run,
    ZapLine,
    Anchor,
    PreviousAnchor,
    NextAnchor,
    Verbatim,
    Cycle,
    Spell,
    Linter,
    Formatter,
    Suspend,
    Toggle(Toggle),
}
impl Cmd {
    /// Whether the command changes the text or the file, so not in view mode.
    pub fn edits(self) -> bool {
        use Cmd::*;
        matches!(
            self,
            WriteOut
                | Save
                | Replace
                | Cut
                | Paste
                | Execute
                | Justify
                | JustifyAll
                | Undo
                | Redo
                | Tab
                | Enter
                | Backspace
                | Delete
                | ChopLeft
                | ChopRight
                | CutTillEnd
                | Indent
                | Unindent
                | Comment
                | Complete
                | ZapLine
                | Verbatim
                | Spell
                | Formatter
        )
    }
    /// Whether the command goes elsewhere in the text, and lets go of what Shift marked.
    pub fn travels(self) -> bool {
        use Cmd::*;
        matches!(
            self,
            Left | Right
                | WordLeft
                | WordRight
                | Home
                | End
                | Up
                | Down
                | BlockUp
                | BlockDown
                | ParagraphStart
                | ParagraphEnd
                | PageUp
                | PageDown
                | FirstLine
                | LastLine
        )
    }
    /// The same for a command that can also stay where it is, and then lets go of nothing.
    pub fn may_travel(self) -> bool {
        use Cmd::*;
        matches!(
            self,
            Next | Previous
                | Bracket
                | ScrollUp
                | ScrollDown
                | TopRow
                | BottomRow
                | PreviousAnchor
                | NextAnchor
        )
    }
    /// Whether the help text has the command.
    pub fn pages(self) -> bool {
        use Cmd::*;
        matches!(
            self,
            Exit | Help
                | Cycle
                | Up
                | Down
                | PageUp
                | PageDown
                | FirstLine
                | LastLine
                | Where
                | WhereWas
                | Next
                | Previous
        )
    }
    pub fn restricted(self) -> bool {
        use Cmd::*;
        matches!(
            self,
            Insert | Execute | Spell | Linter | Formatter | Suspend
        )
    }
}

/// The command of a key in the text; `modern` selects the -/ bindings.
pub(super) fn command(key: &Key, meta: bool, modern: bool) -> Option<Cmd> {
    use Cmd::*;
    if let Key::Modified(base, bits) = key {
        return modified(base, *bits, modern);
    }
    if meta {
        return match key {
            Key::Byte(c) => with_meta(*c),
            Key::Delete => Some(ZapLine),
            Key::Insert => Some(Anchor),
            Key::Backspace => Some(ChopLeft),
            Key::Home => Some(TopRow),
            Key::End => Some(BottomRow),
            Key::PageUp => Some(PreviousAnchor),
            Key::PageDown => Some(NextAnchor),
            Key::Up => Some(ScrollUp),
            Key::Down => Some(ScrollDown),
            Key::Left => Some(PreviousFile),
            Key::Right => Some(NextFile),
            _ => None,
        };
    }
    Some(match key {
        Key::Left => Left,
        Key::Right => Right,
        Key::Up => Up,
        Key::Down => Down,
        Key::Home => Home,
        Key::End => End,
        Key::PageUp | Key::Function(7) => PageUp,
        Key::PageDown | Key::Function(8) => PageDown,
        Key::Enter => Enter,
        Key::Backspace => Backspace,
        Key::Delete => Delete,
        Key::Insert | Key::Function(5) => Insert,
        Key::Function(1) => Help,
        Key::Function(2) => Exit,
        Key::Function(3) => WriteOut,
        Key::Function(4) => Justify,
        Key::Function(6) => Where,
        Key::Function(9) => Cut,
        Key::Function(10) => Paste,
        Key::Function(11) => Location,
        Key::Function(12) => Spell,
        Key::Byte(c @ 0..=31) => return control(*c, modern),
        _ => return None,
    })
}
fn control(c: u8, modern: bool) -> Option<Cmd> {
    use Cmd::*;
    if modern {
        let cmd = match c {
            8 => Help,
            17 => Exit,
            23 => WriteOut,
            15 => Insert,
            6 => Where,
            2 => WhereWas,
            4 => Previous,
            7 => Next,
            18 => Replace,
            24 => Cut,
            3 => Copy,
            22 => Paste,
            5 => Execute,
            16 => Location,
            20 => GoTo,
            26 => Undo,
            25 => Redo,
            1 => Mark,
            10 => Justify,
            14 => return None,
            _ => return control(c, false),
        };
        return Some(cmd);
    }
    Some(match c {
        0 => WordRight,
        1 => Home,
        2 => WhereWas,
        3 => Location,
        4 => Delete,
        5 => End,
        6 | 23 => Where,
        7 => Help,
        9 => Tab,
        10 => Justify,
        11 => Cut,
        12 => Cycle,
        14 => Down,
        15 => WriteOut,
        16 => Up,
        17 => WhereWas,
        18 => Insert,
        19 => Save,
        20 => Execute,
        21 => Paste,
        22 => PageDown,
        24 => Exit,
        25 => PageUp,
        26 => Suspend,
        28 => Replace,
        29 => Complete,
        30 => Mark,
        31 => GoTo,
        _ => return None,
    })
}
fn with_meta(c: u8) -> Option<Cmd> {
    use super::menus::Toggle as T;
    use Cmd::*;
    Some(match c.to_ascii_lowercase() {
        b'a' => Mark,
        b'b' | b'q' => Previous,
        b'c' => Toggle(T::Constant),
        b'd' => Count,
        b'e' => Redo,
        b'f' | b'w' => Next,
        b'g' => GoTo,
        b'h' => Toggle(T::SmartHome),
        b'i' => Toggle(T::AutoIndent),
        b'j' => JustifyAll,
        b'k' => Toggle(T::CutToEnd),
        b'l' => Toggle(T::HardWrap),
        b'm' => Toggle(T::Mouse),
        b'n' | b'#' => Toggle(T::Numbers),
        b'o' => Toggle(T::TabsToSpaces),
        b'p' => Toggle(T::Whitespace),
        b'r' => Replace,
        b's' | b'$' => Toggle(T::SoftWrap),
        b't' => CutTillEnd,
        b'u' => Undo,
        b'v' => Verbatim,
        b'x' => Toggle(T::NoHelp),
        b'y' => Toggle(T::Color),
        b'z' => Toggle(T::Zero),
        b'6' | b'^' => Copy,
        b']' => Bracket,
        b'(' | b'9' => ParagraphStart,
        b')' | b'0' => ParagraphEnd,
        b'\\' | b'|' => FirstLine,
        b'/' | b'?' => LastLine,
        b',' | b'<' => PreviousFile,
        b'.' | b'>' => NextFile,
        b' ' => WordLeft,
        b'-' | b'_' => ScrollUp,
        b'+' | b'=' => ScrollDown,
        b'7' => BlockUp,
        b'8' => BlockDown,
        b'{' => Unindent,
        b'}' => Indent,
        b'3' => Comment,
        b':' => Record,
        b';' => Run,
        b'"' => Anchor,
        b'\'' => NextAnchor,
        _ => return None,
    })
}
/// `bits` are Shift 1, Alt 2, and Control 4.
fn modified(base: &Key, bits: u8, modern: bool) -> Option<Cmd> {
    use Cmd::*;
    Some(match (base, bits & 6) {
        (Key::Byte(9), 0) => Unindent,
        (Key::Byte(b'h'), 4) if modern => Help,
        (Key::Function(_), _) => return None,
        (Key::Delete, 0) => Backspace,
        (Key::Up, 2) if bits & 1 != 0 => PageUp,
        (Key::Down, 2) if bits & 1 != 0 => PageDown,
        (Key::Left, 2) if bits & 1 != 0 => Home,
        (Key::Right, 2) if bits & 1 != 0 => End,
        (_, 2) if bits & 1 != 0 => return None,
        (_, 0) => return command(base, false, modern),
        (Key::Left, 2) => PreviousFile,
        (Key::Right, 2) => NextFile,
        (Key::Up, 2) => ScrollUp,
        (Key::Down, 2) => ScrollDown,
        (Key::Home, 2) => TopRow,
        (Key::End, 2) => BottomRow,
        (Key::PageUp, 2) => PreviousAnchor,
        (Key::PageDown, 2) => NextAnchor,
        (Key::Insert, 2) => Anchor,
        (Key::Delete, 2) => ZapLine,
        (Key::Left, 4) => WordLeft,
        (Key::Right, 4) => WordRight,
        (Key::Up, 4) => BlockUp,
        (Key::Down, 4) => BlockDown,
        (Key::Home, 4) => FirstLine,
        (Key::End, 4) => LastLine,
        (Key::Delete, 4) if bits & 1 != 0 => ChopLeft,
        (Key::Delete, 4) => ChopRight,
        _ => return None,
    })
}

pub(super) type Hint = (&'static str, &'static str);
/// Which help lines to show.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Menu {
    Main {
        several: bool,
    },
    Search,
    SearchToReplace,
    /// A search in the help text.
    SearchHelp,
    ReplaceWith,
    Write,
    Insert,
    Execute,
    GoTo,
    YesNo {
        all: bool,
    },
    Viewer,
    Browser,
    GoToDirectory,
    FindFile,
    Spell,
    Linter,
}
impl Menu {
    /// The menu by the names of a nanorc file.
    pub fn bit(self) -> keymap::Menus {
        match self {
            Self::Main { .. } => keymap::MAIN,
            Self::Search | Self::SearchHelp => keymap::SEARCH,
            Self::SearchToReplace => keymap::REPLACE,
            Self::ReplaceWith => keymap::WITH,
            Self::Write => keymap::WRITE,
            Self::Insert => keymap::INSERT,
            Self::Execute => keymap::EXECUTE,
            Self::GoTo => keymap::GOTO,
            Self::YesNo { .. } => keymap::YESNO,
            Self::Viewer => keymap::HELP,
            Self::Browser => keymap::BROWSER,
            Self::GoToDirectory => keymap::GOTO_DIR,
            Self::FindFile => keymap::FIND_FILE,
            Self::Spell => keymap::SPELL,
            Self::Linter => keymap::LINTER,
        }
    }
}
/// The key that gives now what a default key of the help lines gives, and what it does. A
/// function without a key is not in the lines.
type Shown = (String, &'static str);
/// Those, and how many there would be if each function had a key: that sets their width.
fn shown(menu: Menu, o: &Config) -> (Vec<Shown>, usize) {
    let bit = menu.bit();
    let hints = hints(menu, o);
    let mut count = hints.len();
    let mut all: Vec<Shown> = hints
        .into_iter()
        .filter_map(|(key, label)| Some((o.keys.now(bit, key, o.modern)?, label)))
        .collect();
    if menu == Menu::Write {
        if let Some(key) = o.keys.extra(bit, "discardbuffer") {
            all.push((key, "Discard buffer"));
            count += 1
        }
    }
    (all, count)
}
const MOVES: [Hint; 28] = [
    ("M-]", "To Bracket"),
    ("^B", "Where Was"),
    ("M-B", "Previous"),
    ("M-F", "Next"),
    ("◂", "Back"),
    ("▸", "Forward"),
    ("^◂", "Prev Word"),
    ("^▸", "Next Word"),
    ("^A", "Home"),
    ("^E", "End"),
    ("^P", "Prev Line"),
    ("^N", "Next Line"),
    ("M-▴", "Scroll Up"),
    ("M-▾", "Scroll Down"),
    ("^▴", "Prev Block"),
    ("^▾", "Next Block"),
    ("M-(", "Begin of Paragr."),
    ("M-)", "End of Paragraph"),
    ("M-Home", "Top Row"),
    ("M-End", "Bottom Row"),
    ("^Y", "Prev Page"),
    ("^V", "Next Page"),
    ("M-\\", "First Line"),
    ("M-/", "Last Line"),
    ("M-◂", "Prev File"),
    ("M-▸", "Next File"),
    ("^I", "Tab"),
    ("^M", "Enter"),
];
/// Name the keys that move the cursor under -/.
fn modernize(entries: &mut [Hint]) {
    for h in entries {
        h.0 = match h.0 {
            "M-B" => "^D",
            "M-F" => "^G",
            "^A" => "Home",
            "^E" => "End",
            "^P" => "▴",
            "^N" => "▾",
            "^X" => "^H",
            "^Y" => "PgUp",
            "^V" => "PgDn",
            same => same,
        }
    }
}
/// The entries of a menu, in the order they fill the two lines: top, bottom.
pub(super) fn hints(menu: Menu, o: &Config) -> Vec<Hint> {
    let mut all: Vec<Hint> = match menu {
        Menu::Main { several } => {
            let leave = if several { "Close" } else { "Exit" };
            let mut v = if o.modern {
                vec![
                    ("^H", "Help"),
                    ("^Q", leave),
                    ("^W", "Write Out"),
                    ("^O", "Read File"),
                    ("^F", "Where Is"),
                    ("^R", "Replace"),
                    ("^X", "Cut"),
                    ("^V", "Paste"),
                    ("^E", "Execute"),
                    ("^J", "Justify"),
                    ("^P", "Location"),
                    ("^T", "Go To Line"),
                    ("^Z", "Undo"),
                    ("^Y", "Redo"),
                    ("^A", "Set Mark"),
                    ("^C", "Copy"),
                ]
            } else if o.restricted {
                vec![
                    ("^G", "Help"),
                    ("^X", leave),
                    ("^O", "Write Out"),
                    ("^J", "Justify"),
                    ("^F", "Where Is"),
                    ("^\\", "Replace"),
                    ("^K", "Cut"),
                    ("^U", "Paste"),
                    ("^C", "Location"),
                    ("^/", "Go To Line"),
                ]
            } else {
                vec![
                    ("^G", "Help"),
                    ("^X", leave),
                    ("^O", "Write Out"),
                    ("^R", "Read File"),
                    ("^F", "Where Is"),
                    ("^\\", "Replace"),
                    ("^K", "Cut"),
                    ("^U", "Paste"),
                    ("^T", "Execute"),
                    ("^J", "Justify"),
                    ("^C", "Location"),
                    ("^/", "Go To Line"),
                ]
            };
            if !o.modern {
                v.extend([
                    ("M-U", "Undo"),
                    ("M-E", "Redo"),
                    ("M-A", "Set Mark"),
                    ("M-6", "Copy"),
                ]);
            }
            v.extend(MOVES);
            if o.modern {
                modernize(&mut v[16..])
            }
            v.extend(if o.modern {
                [("Bsp", "Backspace"), ("Del", "Delete")]
            } else {
                [("^H", "Backspace"), ("^D", "Delete")]
            });
            v
        }
        Menu::Search => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-C", "Case Sens"),
            ("M-R", "Reg.exp."),
            ("M-B", "Backwards"),
            ("^R", "Replace"),
            ("^P", "Older"),
            ("^N", "Newer"),
            ("^T", "Go To Line"),
        ],
        Menu::SearchToReplace => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-C", "Case Sens"),
            ("M-R", "Reg.exp."),
            ("M-B", "Backwards"),
            ("^R", "No Replace"),
            ("^P", "Older"),
            ("^N", "Newer"),
        ],
        Menu::SearchHelp => vec![("^C", "Cancel")],
        Menu::ReplaceWith => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("^P", "Older"),
            ("^N", "Newer"),
        ],
        Menu::Write if o.restricted => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-D", "DOS Format"),
            ("M-M", "Mac Format"),
        ],
        Menu::Write => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-D", "DOS Format"),
            ("M-M", "Mac Format"),
            ("M-A", "Append"),
            ("M-P", "Prepend"),
            ("M-B", "Backup File"),
            ("^T", "Browse"),
        ],
        Menu::Insert if o.view => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-N", "No Conversion"),
            ("^T", "Browse"),
        ],
        Menu::Insert => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("M-F", "New Buffer"),
            ("M-N", "No Conversion"),
            ("^X", "Execute Command"),
            ("^T", "Browse"),
        ],
        Menu::Execute => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("^P", "Older"),
            ("^N", "Newer"),
            ("M-F", "New Buffer"),
            ("M-\\", "Pipe Text"),
            ("^S", "Spell Check"),
            ("^Y", "Linter"),
            ("^J", "Full Justify"),
            ("^O", "Formatter"),
            ("^V", "Cut Till End"),
            ("^Z", "Suspend"),
        ],
        Menu::GoTo => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("^W", "Begin of Paragr."),
            ("^O", "End of Paragraph"),
            ("^Y", "First Line"),
            ("^V", "Last Line"),
            ("^T", "Go To Text"),
        ],
        Menu::Linter => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("^Y", "Previous Linter message"),
            ("^V", "Next Linter message"),
        ],
        Menu::GoToDirectory | Menu::Spell => vec![("^G", "Help"), ("^C", "Cancel")],
        Menu::FindFile => vec![
            ("^G", "Help"),
            ("^C", "Cancel"),
            ("^P", "Older"),
            ("^N", "Newer"),
            ("^Y", "First File"),
            ("^V", "Last File"),
        ],
        Menu::YesNo { all: true } => {
            vec![(" Y", "Yes"), (" N", "No"), (" A", "All"), ("^C", "Cancel")]
        }
        Menu::YesNo { all: false } => vec![(" Y", "Yes"), (" N", "No"), ("", ""), ("^C", "Cancel")],
        Menu::Viewer => vec![
            ("^L", "Refresh"),
            ("^X", "Close"),
            ("^F", "Where Is"),
            ("^B", "Where Was"),
            ("M-B", "Previous"),
            ("M-F", "Next"),
            ("^P", "Prev Line"),
            ("^N", "Next Line"),
            ("^Y", "Prev Page"),
            ("^V", "Next Page"),
            ("M-\\", "First Line"),
            ("M-/", "Last Line"),
        ],
        Menu::Browser => vec![
            ("^G", "Help"),
            ("^X", "Close"),
            ("^/", "Go To Dir"),
            ("^L", "Refresh"),
            ("^F", "Where Is"),
            ("^B", "Where Was"),
            ("M-B", "Previous"),
            ("M-F", "Next"),
            ("◂", "Back"),
            ("▸", "Forward"),
            ("^P", "Prev Line"),
            ("^N", "Next Line"),
            ("^Y", "Prev Page"),
            ("^V", "Next Page"),
            ("M-\\", "First File"),
            ("M-/", "Last File"),
            ("^◂", "Left Column"),
            ("^▸", "Right Column"),
            ("^▴", "Top Row"),
            ("^▾", "Bottom Row"),
        ],
    };
    if o.modern && matches!(menu, Menu::Viewer | Menu::Browser) {
        modernize(&mut all)
    }
    if o.modern && all[0].0 == "^G" {
        all[0].0 = "^H";
    }
    if o.modern && menu == Menu::Browser {
        all[1].0 = "^Q"
    }
    all
}
/// How many pairs of entries go side by side, and how wide each is.
fn cells(menu: Menu, entries: usize, cols: usize) -> (usize, usize) {
    if matches!(menu, Menu::YesNo { .. }) {
        return (cols.div_ceil(16).min(5), 16);
    }
    let across = ((cols + 40) / 20).min(entries.div_ceil(2)).max(1);
    (across, (cols / across).max(1))
}
/// The keys that the entry at a place in the help lines names.
pub(super) fn keys_at(menu: Menu, o: &Config, cols: usize, row: usize, col: usize) -> Vec<Key> {
    let (all, count) = shown(menu, o);
    let (across, cell) = cells(menu, count, cols);
    let entry = all.get((col / cell).min(across - 1) * 2 + row);
    let name = entry.map_or("", |e| &e.0);
    match name.as_bytes() {
        [b' ', c] => vec![Key::Byte(*c)],
        _ => keymap::keys_of(name),
    }
}
/// The two help lines.
pub(super) fn help_rows(menu: Menu, o: &Config, cols: usize) -> [view::Row; 2] {
    let mut rows = [view::Row::default(), view::Row::default()];
    let (all, count) = shown(menu, o);
    let (across, cell) = cells(menu, count, cols);
    let key_style = o.style(options::Part::Key);
    let label_style = o.style(options::Part::Function);
    for (i, (key, label)) in all.iter().take(across * 2).enumerate() {
        let start = i / 2 * cell;
        // The last one of a row has the rest of it.
        let end = if i / 2 + 1 == across || i + 2 >= all.len() {
            cols
        } else {
            start + cell
        };
        let row = &mut rows[i % 2];
        let col = row.put(start, key.as_bytes(), end, key_style);
        if !label.is_empty() {
            row.put(col + 1, label.as_bytes(), end, label_style);
        }
    }
    rows
}

/// The text of the help viewer.
pub(super) fn help_text(o: &Config, menu: Menu) -> Vec<u8> {
    let mut text = String::from(
        " nano edits text files in the terminal.  The title bar names the file and
 says when its text is not saved, the status line above the two lowest
 rows shows messages and asks for what a command needs, and the two lowest
 rows list the keys used most.

 A key written ^X is Control with X, and M-X is Alt (or Escape, and then X)
 with X.  In a question, ^C goes back to the text without an answer.

 These keys work here:

",
    );
    let mut add = |key: &str, label: &str| {
        text.push(' ');
        text.push_str(key);
        text.push_str(&" ".repeat(10_usize.saturating_sub(width_of(key))));
        text.push_str(label);
        text.push('\n');
    };
    for (key, label) in shown(menu, o).0 {
        if !label.is_empty() {
            add(key.trim_start(), label);
        }
    }
    let now = |key| o.keys.now(menu.bit(), key, false);
    if matches!(menu, Menu::Main { .. }) {
        for (key, label) in [
            ("M-J", "Justify the whole text"),
            ("M-T", "Cut to the end of the text"),
            ("M-D", "Count lines, words, and characters"),
            ("M-V", "Insert the next key as it is, or a Unicode code"),
            ("M-{", "Unindent the line or region"),
            ("M-}", "Indent the line or region"),
            ("M-3", "Comment or uncomment the line or region"),
            ("^]", "Complete the word before the cursor"),
            ("M-:", "Start or stop the recording of keys"),
            ("M-;", "Run the recorded keys"),
            ("M-Del", "Throw away the line or region"),
            ("M-Ins", "Set or remove an anchor on the line"),
            ("M-PgUp", "Go to the anchor before"),
            ("M-PgDn", "Go to the anchor after"),
            ("^L", "Move the line to the center, top, and bottom"),
            ("^S", "Save without a question"),
        ] {
            if let Some(key) = now(key) {
                add(&key, label)
            }
        }
        add("", "");
        for (key, label) in [
            ("M-X", "Help lines on or off"),
            ("M-C", "Cursor position on or off"),
            ("M-Z", "Title and status bars on or off"),
            ("M-S", "Soft wrapping of long lines on or off"),
            ("M-N", "Line numbers on or off"),
            ("M-P", "Marks for tabs and spaces on or off"),
            ("M-Y", "Colors on or off"),
            ("M-H", "Smart Home key on or off"),
            ("M-I", "Automatic indentation on or off"),
            ("M-K", "Cutting from the cursor to the line end on or off"),
            ("M-L", "Hard wrapping of long lines on or off"),
            ("M-O", "Spaces for typed tabs on or off"),
            ("M-M", "Mouse on or off"),
        ] {
            if let Some(key) = now(key) {
                add(&key, label)
            }
        }
    }
    text.into_bytes()
}
fn width_of(s: &str) -> usize {
    view::width(s.as_bytes())
}
