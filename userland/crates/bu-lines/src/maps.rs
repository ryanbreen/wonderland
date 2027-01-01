//! Mappings and abbreviations: Vim's reference manual, map.txt.
use super::{locks::Changes, seen, Editor, Lock, Result, WRITE};
use std::{any::Any, cmp::Reverse, collections::BTreeMap, io::Write};

/// Types keys as a screen editor does, for :normal. The editor owns it while a command runs.
pub trait Typist {
    /// Type keys in the line where the editor is: at its start, or where the cursor is.
    fn type_keys(
        &mut self,
        editor: &mut Editor,
        keys: &[u8],
        start: bool,
        mapped: bool,
        out: &mut dyn Write,
    );
    /// Do what a command wants of the windows. Returns whether that was all of it, which it
    /// is not for one that closes the last window.
    fn window(
        &mut self,
        editor: &mut Editor,
        command: WindowCommand,
        out: &mut dyn Write,
    ) -> Result<bool>;
    /// Give away the change that the dot repeats, and take one back: those of functions are none.
    fn lend_change(&mut self) -> Box<dyn Any>;
    fn take_change(&mut self, change: Box<dyn Any>);
    fn into_any(self: Box<Self>) -> Box<dyn Any>;
}

/// What a command wants of the windows: Vim's reference manual, windows.txt.
#[derive(Clone, Debug)]
pub enum WindowCommand {
    /// Do in the menu that is shown what the user did.
    Menu(super::Press),
    /// Make another window for the text, and go to it.
    Split {
        across: bool,
        side: Side,
        /// Its rows or columns.
        size: Option<usize>,
    },
    /// Close the window. The last one stays, and with `hide` so does its text.
    Close {
        force: bool,
        hide: bool,
    },
    /// Close another window by its identity, without going there.
    Shut {
        id: usize,
        force: bool,
        hide: bool,
    },
    /// Close all other windows.
    Only {
        force: bool,
    },
    /// Close the other windows that show a file, and this one too if others are left.
    Forget(usize),
    /// Name the alternate file of the window that was split.
    Alternate(usize),
    /// Name the window that was the current one before, by its identity.
    Before(usize),
    /// Give the window, or the one with a number, more or fewer rows or columns.
    Resize {
        across: bool,
        size: Size,
        window: Option<usize>,
    },
    /// What a key does after Ctrl-W.
    Key {
        key: u8,
        count: Option<usize>,
    },
    /// Go to a window by its number, from 1. Fails if there is none.
    Go(usize),
    /// Go to a window by its identity, on whichever tab page it is. Fails if there is none.
    Enter(usize),
    /// The same for a while: no event comes, and with Return cursor, mode, and selection of the
    /// window where the user types are as they were.
    Visit(usize),
    Return,
    /// Make a pop-up window with a file, which Editor::popped names then.
    Pop(usize),
    /// Take one away, and its text if nobody else has it.
    Unpop(usize),
    /// Show another file in one.
    Fill {
        popup: usize,
        file: usize,
    },
    /// Go to the first window that shows a file. Fails if there is none.
    Find {
        file: usize,
        /// Whether the windows of the other tab pages count.
        pages: bool,
    },
    /// Whether a window of this page shows a file.
    Shows(usize),
    /// Close the windows of this page but one for each of some files, and those whose text
    /// would be lost. Fails if there is none to stay, which leaves the current one.
    Keep(Vec<usize>),
    /// Put the windows of the page in one line, those of some files last and in this order,
    /// and go to the first window, or to the one with the first of the files.
    Line {
        files: Vec<usize>,
        across: bool,
        top: bool,
    },
    Tab(TabCommand),
    /// Say where the windows are, in Editor::shapes.
    Describe,
    /// Say how the windows share their pages, in Editor::nests.
    Nest,
    /// Say how far back the user is in the lists of jumps and changes, in Editor::trail_back.
    Trails,
    /// Go to where a name is declared, in this function or in the file. Fails if it is not.
    Declaration {
        name: Vec<u8>,
        local: bool,
    },
    /// Say where a character is in a window, in Editor::cells: its row, its first and its last
    /// column, and the one of the cursor there. They stay empty if it is not on the screen.
    Cells {
        window: usize,
        row: usize,
        col: usize,
    },
    /// Say where the mouse was last, in Editor::cells: the row and the column of the screen, the
    /// window, the row and the column there, and the line and the column of the text with how
    /// far that is behind the start of its character. All are from 1, and 0 where there is none.
    Pointer,
    /// Bring the comparison of the texts of this page up to date.
    Compare,
    /// Give the options that another window has to Editor::options_there.
    Options(usize),
    /// Give a row of the screen to Editor::screen_row.
    Screen(usize),
    /// Say with a number in Editor::cells how a cell of the screen looks.
    ScreenLook {
        row: usize,
        col: usize,
    },
    /// Draw the screen while the command goes on.
    Redraw,
    /// Bring all windows with scrollbind to where this one is.
    Bind,
    /// Give the histories to Editor::histories, or take them back from there.
    Histories,
    /// Print the list of jumps, or that of changes.
    ListPlaces {
        changes: bool,
    },
    /// Work out the indent of a line as C has it, in Editor::indentation.
    Indentation(usize),
    /// Move the line below a window, or the one to its right.
    Pull {
        window: usize,
        across: bool,
        by: isize,
    },
    /// Put a window beside another one, both by their identities.
    Join {
        window: usize,
        to: usize,
        across: bool,
        after: bool,
        size: Option<usize>,
    },
    /// Print the lines that were typed, from one number to another.
    History {
        searches: bool,
        first: isize,
        last: isize,
    },
}

/// What a command wants of the tab pages, which have numbers from 1.
#[derive(Clone, Copy, Debug)]
pub enum TabCommand {
    /// Go to a page. Fails if there is none.
    Go(usize),
    Close {
        page: usize,
        force: bool,
    },
    /// Close all pages but this one.
    Only {
        page: usize,
        force: bool,
    },
    /// Put the current page after another one, or before the first one for 0.
    Move(usize),
    /// Print the pages and their windows.
    List,
}

/// Where a new window comes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Side {
    /// Where the options splitbelow and splitright say.
    #[default]
    Usual,
    Before,
    After,
    /// At a side of the screen.
    First,
    Last,
    /// In a tab page of its own after another one, or before the first one for 0.
    Page(usize),
}

#[derive(Clone, Copy, Debug)]
pub enum Size {
    Most,
    Exactly(usize),
    More(isize),
}

const NO_WINDOWS: &str = "There are no windows without a screen";

impl Editor {
    pub(crate) fn window_command(
        &mut self,
        command: WindowCommand,
        out: &mut dyn Write,
    ) -> Result<bool> {
        use WindowCommand::{
            Alternate, Cells, Declaration, Describe, Histories, History, Indentation,
            ListPlaces, Nest, Pointer, Screen, Shows, Trails,
        };
        match command {
            Alternate(_) | WindowCommand::Compare | Describe | History { .. } | Shows(_) => {}
            Cells { .. } | Declaration { .. } | Histories | Pointer | Screen(_) => {}
            Indentation(_) | ListPlaces { .. } | Nest | Trails => {}
            WindowCommand::Tab(TabCommand::List) | WindowCommand::Options(_) => {}
            // What is done there says itself what it changes.
            WindowCommand::Visit(_) | WindowCommand::Return => {}
            WindowCommand::Unpop(_) | WindowCommand::Menu(_) => {}
            WindowCommand::Resize { .. } => self.may(Changes::Outside)?,
            _ => self.may(Changes::Windows)?,
        }
        let returns = matches!(command, WindowCommand::Return);
        if self.aside.is_some()
            && !returns
            && !matches!(command, Histories | Screen(_) | WindowCommand::Compare)
        {
            return match command {
                WindowCommand::Close { .. } => {
                    self.aside_closes = true;
                    Ok(true)
                }
                _ => self.not_aside().map(|()| false),
            };
        }
        if !self.ask && !returns {
            // Q leaves the windows of the screen there, and they can go away without it.
            let many = !self.elsewhere.is_empty();
            match command {
                WindowCommand::Go(number) if !many => return Ok(number == 1),
                WindowCommand::Enter(id) if !many => return Ok(id == self.window_id),
                WindowCommand::Close { .. }
                | WindowCommand::Shut { .. }
                | WindowCommand::Forget(_)
                | WindowCommand::Go(_)
                | WindowCommand::Enter(_)
                | WindowCommand::Visit(_)
                | WindowCommand::Find { .. }
                | WindowCommand::Only { .. } => {
                    if !many {
                        return Ok(false);
                    }
                }
                _ => return Err(NO_WINDOWS),
            }
        }
        let mut typist = self
            .typist
            .take()
            .ok_or("Recursive use of a window command")?;
        let result = typist.window(self, command, out);
        self.typist = Some(typist);
        // An event of the windows can have thrown something.
        let done = result?;
        self.thrown_by_keys().map(|()| done)
    }
}

mod listed;

/// The keys that take the place of others.
#[derive(Clone, Debug)]
pub struct Mapping {
    pub keys: Vec<u8>,
    /// The same as the command that made this has them.
    pub text: Vec<u8>,
    /// Whether they can be mapped again.
    pub again: bool,
    /// Whether only mappings of a script's own can come in them.
    pub local: bool,
    /// Whether the message line shows no command that they type.
    pub silent: bool,
    /// Whether the keys are an expression, whose value is what is typed.
    pub expression: bool,
    /// Whether it is used at once, when others start with the same keys.
    pub now: bool,
    /// The number of the script that made it.
    pub script: usize,
    /// The line of the script that made it.
    pub row: usize,
    /// When this was made: the higher the later.
    made: usize,
}

impl Mapping {
    /// The keys as a listing shows them, where a space has a name only at an end.
    pub(crate) fn shown(&self) -> Vec<u8> {
        shown_keys(&self.keys)
    }
}
/// The keys as functions of a script show them, where no space has a name.
pub(crate) fn plain_keys(keys: &[u8]) -> Vec<u8> {
    let parts = keys.split(|&b| b == b' ').map(|part| match part {
        [] => Vec::new(),
        _ => shown(part),
    });
    match keys {
        [] => shown(keys),
        _ => parts.collect::<Vec<_>>().join(&b' '),
    }
}
pub(crate) fn shown_keys(keys: &[u8]) -> Vec<u8> {
    let (start, end) = match keys {
        [] | [b' '] => return shown(keys),
        keys => (keys.starts_with(b" "), keys.ends_with(b" ")),
    };
    let name = |is: bool| if is { &b"<Space>"[..] } else { b"" };
    let inner = &keys[usize::from(start)..keys.len() - usize::from(end)];
    let parts = inner.split(|&b| b == b' ').map(|part| match part {
        [] => Vec::new(),
        _ => shown(part),
    });
    let inner = parts.collect::<Vec<_>>().join(&b' ');
    [name(start), &inner, name(end)].concat()
}

type Table = BTreeMap<Vec<u8>, Mapping>;

/// The modes that have mappings: normal, visual, select, after an operator, insert, the command
/// line, and two whose mappings nothing here uses: those of a language and of a terminal.
const MODES: &[u8] = b"nxsoiclt";

pub(crate) const KNOWN_KEYS: &str = "Mapping already exists for";
pub(crate) const KNOWN_SHORT: &str = "Abbreviation already exists for";
pub(crate) const GLOBAL_KEYS: &str = "Global mapping already exists for";
pub(crate) const GLOBAL_SHORT: &str = "Global abbreviation already exists for";

/// What :map and :abbreviate made, for all files or for one.
#[derive(Default)]
struct Tables {
    maps: [Table; MODES.len()],
    /// Abbreviations of insert mode and of the command line.
    short: [Table; 2],
}

impl Tables {
    fn of(&self, short: bool) -> &[Table] {
        match short {
            true => &self.short,
            false => &self.maps,
        }
    }
    fn of_mut(&mut self, short: bool) -> &mut [Table] {
        match short {
            true => &mut self.short,
            false => &mut self.maps,
        }
    }
}

#[derive(Default)]
pub(crate) struct Maps {
    all: Tables,
    /// Those with <buffer>, by the number of the file.
    own: BTreeMap<usize, Tables>,
    /// What <Leader> and <LocalLeader> stand for.
    leaders: [Option<Vec<u8>>; 2],
    /// How many mappings were ever made.
    made: usize,
}

impl Editor {
    /// The keys of all mappings, for Tab.
    pub(crate) fn map_names(&self) -> Vec<Vec<u8>> {
        let own = self.maps.own.get(&self.number);
        let tables = own.into_iter().chain([&self.maps.all]);
        let mut all: Vec<_> = tables
            // Those that :map has.
            .flat_map(|tables| tables.maps[..4].iter().flat_map(BTreeMap::keys))
            .map(|keys| shown(keys))
            .collect();
        all.sort_unstable();
        all.dedup();
        all
    }
}

/// :lnoremap.
pub(crate) const LANGUAGE: MapCommand = MapCommand {
    short: false,
    modes: b"l",
    remove: false,
    clear: false,
    again: false,
};
/// Where the mappings of languages are.
const LETTERS: usize = 6;

impl Maps {
    /// Take away a mapping of a language that a file has of its own.
    pub(crate) fn forget_letter(&mut self, number: usize, keys: &[u8]) {
        if let Some(own) = self.own.get_mut(&number) {
            own.maps[LETTERS].remove(keys);
        }
    }
    /// Whether there are mappings of a language for a file.
    pub(crate) fn has_letters(&self, number: usize) -> bool {
        let own = self.own.get(&number).into_iter();
        let mut tables = own.chain([&self.all]);
        tables.any(|tables| !tables.maps[LETTERS].is_empty())
    }
    /// The keys that a mapping types. Vim's reference manual, <Nop>: that alone is none.
    fn typed_keys(&self, text: &[u8], script: usize) -> Vec<u8> {
        match text.eq_ignore_ascii_case(b"<nop>") {
            true => Vec::new(),
            false => self.keys(text, script),
        }
    }
    /// What <Leader> or <LocalLeader> stands for.
    pub(crate) fn set_leader(&mut self, which: usize, keys: Option<Vec<u8>>) {
        self.leaders[which] = keys;
    }
    /// A file is gone, and its mappings go with it.
    pub(crate) fn forget(&mut self, number: usize) {
        self.own.remove(&number);
    }
}

/// Special keys in the form in which Vim's registers show one: the byte 0x80 and the key's
/// terminfo capability.
pub const SPECIAL: &[(&str, &[u8; 2])] = &[
    ("up", b"ku"),
    ("down", b"kd"),
    ("left", b"kl"),
    ("right", b"kr"),
    ("home", b"kh"),
    ("end", b"@7"),
    ("del", b"kD"),
    ("delete", b"kD"),
    ("insert", b"kI"),
    ("pageup", b"kP"),
    ("pagedown", b"kN"),
    ("bs", b"kb"),
    ("backspace", b"kb"),
    ("s-tab", b"kB"),
    ("help", b"%1"),
    ("f1", b"k1"),
    ("f2", b"k2"),
    ("f3", b"k3"),
    ("f4", b"k4"),
    ("f5", b"k5"),
    ("f6", b"k6"),
    ("f7", b"k7"),
    ("f8", b"k8"),
    ("f9", b"k9"),
    ("f10", b"k;"),
    ("f11", b"F1"),
    ("f12", b"F2"),
];

/// What the mouse does, in the same form: Vim's reference manual, term.txt (mouse-using) and
/// scroll.txt. A button is pressed, moves, and is released, in this order.
pub const MOUSE: [(&str, [u8; 2]); 19] = [
    ("LeftMouse", *b"\xfd,"),
    ("LeftDrag", *b"\xfd-"),
    ("LeftRelease", *b"\xfd."),
    ("MiddleMouse", *b"\xfd/"),
    ("MiddleDrag", *b"\xfd0"),
    ("MiddleRelease", *b"\xfd1"),
    ("RightMouse", *b"\xfd2"),
    ("RightDrag", *b"\xfd3"),
    ("RightRelease", *b"\xfd4"),
    ("X1Mouse", *b"\xfdY"),
    ("X1Drag", *b"\xfdZ"),
    ("X1Release", *b"\xfd["),
    ("X2Mouse", *b"\xfd\\"),
    ("X2Drag", *b"\xfd]"),
    ("X2Release", *b"\xfd^"),
    ("ScrollWheelUp", *b"\xfdK"),
    ("ScrollWheelDown", *b"\xfdL"),
    ("ScrollWheelLeft", *b"\xfdN"),
    ("ScrollWheelRight", *b"\xfdM"),
];
/// The bits of a modifier that count the clicks: one more of these for each after the first.
pub const CLICK: u8 = 0x20;
const CLICKS: u8 = 3 * CLICK;

/// The two bytes of a special key by its name in small letters.
fn special(name: &str) -> Option<[u8; 2]> {
    let known = SPECIAL.iter().find(|(known, _)| *known == name);
    known.map(|(_, key)| **key).or_else(|| {
        // Vim's reference manual, <MouseDown>: older names of the wheel.
        let name = match name {
            "mousedown" => "scrollwheelup",
            "mouseup" => "scrollwheeldown",
            name => name,
        };
        let mut all = MOUSE.iter();
        let known = all.find(|(known, _)| known.eq_ignore_ascii_case(name));
        known.map(|(_, key)| *key)
    })
}

/// What <Plug>, <SNR>, and <Cmd> are among the keys. No key of a terminal sends one of them.
pub const PLUG: &[u8; 3] = b"\x80\xfdS";
/// A key that does nothing: Vim's reference manual, <Ignore>.
pub const IGNORED_KEY: &[u8; 3] = b"\x80\xfd5";
pub const SCRIPT_KEY: &[u8; 3] = b"\x80\xfdR";
pub const COMMAND_KEY: &[u8; 3] = b"\x80\xfdC";

/// The modifiers of a special key in the registers of Vim, with the letters of their names. A
/// terminal counts Shift as 1, Alt as 2, and Control as 4.
const MODIFIERS: [(char, u8, u8); 3] = [('S', 2, 1), ('C', 4, 4), ('M', 8, 2)];

/// A special key with modifiers, which a terminal gives as bits, in the form in which Vim's
/// registers show it.
pub fn modified_key(bits: u8, name: &[u8; 2]) -> [u8; 6] {
    let mask = MODIFIERS.iter().filter(|m| bits & m.2 != 0).map(|m| m.1);
    let mask = mask.sum::<u8>() | bits & CLICKS;
    [0x80, 0xfc, mask, 0x80, name[0], name[1]]
}

/// The bits of a terminal for the modifiers of such a key.
pub fn modifiers(mask: u8) -> u8 {
    let bits = MODIFIERS.iter().filter(|m| mask & m.1 != 0).map(|m| m.2);
    bits.sum::<u8>() | mask & CLICKS
}

/// A special key whose name has modifiers before it, such as c-left.
fn modified(name: &str) -> Option<Vec<u8>> {
    let (mut bits, mut rest) = (0, name);
    while let Some((before, after)) = rest.split_once('-') {
        bits |= match before {
            "s" => 1,
            "a" | "m" => 2,
            "c" => 4,
            "2" => CLICK,
            "3" => 2 * CLICK,
            "4" => 3 * CLICK,
            _ => return None,
        };
        rest = after;
    }
    let key = special(rest)?;
    (bits != 0).then(|| modified_key(bits, &key).to_vec())
}

/// The keys that a name between < and > stands for.
pub(crate) fn named(name: &str) -> Option<Vec<u8>> {
    let lower = name.to_ascii_lowercase();
    let byte = match lower.as_str() {
        "cr" | "enter" | "return" => 13,
        "nl" | "lf" => 10,
        "esc" => 27,
        "tab" => 9,
        "space" => b' ',
        "bar" => b'|',
        "bslash" => b'\\',
        "lt" => b'<',
        "ignore" => return Some(IGNORED_KEY.to_vec()),
        "plug" => return Some(PLUG.to_vec()),
        "snr" => return Some(SCRIPT_KEY.to_vec()),
        "cmd" => return Some(COMMAND_KEY.to_vec()),
        "c-space" => 0,
        _ => match lower.strip_prefix("c-").map(str::as_bytes) {
            Some([b'h']) => return Some(b"\x80kb".to_vec()),
            Some([b'?']) => return Some(b"\x80kb".to_vec()),
            Some([b @ (b'a'..=b'z' | b'@' | b'[' | b'\\' | b']' | b'^' | b'_')]) => b & 0x1f,
            _ => {
                let Some(key) = special(&lower) else {
                    return modified(&lower);
                };
                return Some(vec![0x80, key[0], key[1]]);
            }
        },
    };
    Some(vec![byte])
}

/// The character that a name such as Char-97 or char-0x61 stands for.
fn numbered(name: &str) -> Option<Vec<u8>> {
    let (start, number) = name.split_at_checked(5)?;
    if !start.eq_ignore_ascii_case("char-") || !number.starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    let code = u32::try_from(super::value::number_of(number.as_bytes())).ok()?;
    Some(char::from_u32(code)?.to_string().into_bytes())
}

impl Maps {
    /// The keys that a text of a :map command stands for, in a script with a number.
    fn keys(&self, text: &[u8], script: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut rest = text;
        while let Some((&b, tail)) = rest.split_first() {
            if b == 22 && !tail.is_empty() {
                out.push(tail[0]);
                rest = &tail[1..];
                continue;
            }
            let end = tail.iter().take(16).position(|&b| b == b'>');
            let name = end.filter(|_| b == b'<').map(|end| &tail[..end]);
            if let Some(name) = name.and_then(|name| std::str::from_utf8(name).ok()) {
                let leader = match name.to_ascii_lowercase().as_str() {
                    "leader" => Some(&self.leaders[0]),
                    "localleader" => Some(&self.leaders[1]),
                    _ => None,
                };
                let keys = match leader {
                    Some(leader) => Some(leader.clone().unwrap_or_else(|| b"\\".to_vec())),
                    None if name.eq_ignore_ascii_case("sid") => {
                        Some([&SCRIPT_KEY[..], format!("{script}_").as_bytes()].concat())
                    }
                    None if name.eq_ignore_ascii_case("scriptcmd") => {
                        let script = format!("{script}_").into_bytes();
                        Some([&COMMAND_KEY[..], SCRIPT_KEY, &script].concat())
                    }
                    None => named(name).or_else(|| numbered(name)),
                };
                if let Some(keys) = keys {
                    out.extend(keys);
                    rest = &tail[name.len() + 1..];
                    continue;
                }
            }
            out.push(b);
            rest = tail;
        }
        out
    }
}

/// What comes after <ScriptCmd>, which the number of a script tells from <Cmd>.
fn rest_of_script_command(b: u8, tail: &[u8]) -> Option<&[u8]> {
    let number = tail
        .strip_prefix(&COMMAND_KEY[1..])
        .filter(|_| b == COMMAND_KEY[0])?
        .strip_prefix(SCRIPT_KEY)?;
    let end = number.iter().position(|b| *b == b'_')?;
    Some(&number[end + 1..])
}
/// Keys as a listing shows them.
pub fn shown(keys: &[u8]) -> Vec<u8> {
    if keys.is_empty() {
        return b"<Nop>".to_vec();
    }
    let mut out = Vec::new();
    let mut rest = keys;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        let mut before = String::new();
        let mut key = tail;
        if let ([0xfc, mask, 0x80, name @ ..], 0x80) = (tail, b) {
            let held = MODIFIERS.iter().rev().filter(|m| mask & m.1 != 0);
            before = held.flat_map(|m| [m.0, '-']).collect();
            if mask & CLICKS != 0 {
                before += &format!("{}-", 1 + (mask & CLICKS) / CLICK);
            }
            key = name;
        }
        let names = [
            (PLUG, "<Plug>"),
            (IGNORED_KEY, "<Ignore>"),
            (SCRIPT_KEY, "<SNR>"),
            (COMMAND_KEY, "<Cmd>"),
        ];
        if let Some(command) = rest_of_script_command(b, tail) {
            out.extend(b"<ScriptCmd>");
            rest = command;
            continue;
        }
        let own = |(sign, _): &&(&[u8; 3], &str)| b == 0x80 && tail.starts_with(&sign[1..]);
        if let Some((_, name)) = names.iter().find(own) {
            out.extend(name.bytes());
            rest = &tail[2..];
            continue;
        }
        if let ([a, c, after @ ..], 0x80) = (key, b) {
            if let Some((name, _)) = MOUSE.iter().find(|(_, key)| *key == [*a, *c]) {
                out.extend(format!("<{before}{name}>").bytes());
                rest = after;
                continue;
            }
            if let Some((name, _)) = SPECIAL.iter().find(|(_, key)| **key == [*a, *c]) {
                let shown = match *name {
                    "bs" => "BS".to_string(),
                    "pageup" => "PageUp".to_string(),
                    "pagedown" => "PageDown".to_string(),
                    "s-tab" => "S-Tab".to_string(),
                    _ => name[..1].to_ascii_uppercase() + &name[1..],
                };
                out.extend(format!("<{before}{shown}>").bytes());
                rest = after;
                continue;
            }
        }
        match b {
            b' ' => out.extend(b"<Space>"),
            13 => out.extend(b"<CR>"),
            9 => out.extend(b"<Tab>"),
            27 => out.extend(b"<Esc>"),
            0..=31 => out.extend([b'<', b'C', b'-', b | 0x40, b'>']),
            _ => out.push(b),
        }
    }
    out
}

/// The names that `command` reads.
pub(crate) const NAMES: [&str; 52] = [
    "map",
    "noremap",
    "unmap",
    "mapclear",
    "nmap",
    "nnoremap",
    "nunmap",
    "nmapclear",
    "vmap",
    "vnoremap",
    "vunmap",
    "vmapclear",
    "xmap",
    "xnoremap",
    "xunmap",
    "xmapclear",
    "smap",
    "snoremap",
    "sunmap",
    "smapclear",
    "omap",
    "onoremap",
    "ounmap",
    "omapclear",
    "imap",
    "inoremap",
    "iunmap",
    "imapclear",
    "cmap",
    "cnoremap",
    "cunmap",
    "cmapclear",
    "lmap",
    "lnoremap",
    "lunmap",
    "lmapclear",
    "tmap",
    "tnoremap",
    "tunmap",
    "tmapclear",
    "abbreviate",
    "noreabbrev",
    "unabbreviate",
    "abclear",
    "iabbreviate",
    "inoreabbrev",
    "iunabbreviate",
    "iabclear",
    "cabbreviate",
    "cnoreabbrev",
    "cunabbreviate",
    "cabclear",
];

/// Keys as a command that maps them can have them: those of the left side without any blank.
fn typed(keys: &[u8], left: bool) -> Vec<u8> {
    let last = keys.len().saturating_sub(1);
    let mut out = Vec::new();
    for (at, part) in keys.split_inclusive(|b| b" |".contains(b)).enumerate() {
        let (part, end) = match part.split_last() {
            Some((end @ (b' ' | b'|'), part)) => (part, Some(*end)),
            _ => (part, None),
        };
        if !part.is_empty() {
            out.extend(shown(part));
        }
        let edge = at == 0 && part.is_empty() || part.is_empty() && out.len() >= last;
        match end {
            Some(b' ') if !left && !edge => out.push(b' '),
            Some(b' ') => out.extend(b"<Space>"),
            Some(_) => out.extend(b"<Bar>"),
            None => {}
        }
    }
    match out.is_empty() {
        true => b"<Nop>".to_vec(),
        // One at the end would be lost.
        false => match out.strip_suffix(b" ") {
            Some(rest) => [rest, b"<Space>"].concat(),
            None => out,
        },
    }
}

impl Editor {
    /// The commands that make the mappings and the abbreviations for all files again, or those
    /// for one. Vim's reference manual, :mksession: what belongs to a script is left out.
    pub(crate) fn map_commands(&self, own: Option<usize>) -> Vec<u8> {
        let mut script = Vec::new();
        let tables = match own {
            None => Some(&self.maps.all),
            Some(file) => self.maps.own.get(&file),
        };
        let Some(tables) = tables else {
            return script;
        };
        const LONG: [(&[usize], &str, &str); 11] = [
            (&[0, 1, 2, 3], "", ""),
            (&[1, 2], "v", ""),
            (&[4, 5], "", "!"),
            (&[0], "n", ""),
            (&[1], "x", ""),
            (&[2], "s", ""),
            (&[3], "o", ""),
            (&[4], "i", ""),
            (&[5], "c", ""),
            (&[6], "l", ""),
            (&[7], "t", ""),
        ];
        const SHORT: [(&[usize], &str, &str); 3] =
            [(&[0, 1], "", ""), (&[0], "i", ""), (&[1], "c", "")];
        for short in [false, true] {
            let kinds = if short { &SHORT[..] } else { &LONG[..] };
            // Those that one command made for several modes, by its number.
            let mut all: BTreeMap<(usize, &[u8]), (u16, &Mapping)> = BTreeMap::new();
            for (mode, table) in tables.of(short).iter().enumerate() {
                for (from, to) in table {
                    let is_own = |keys: &[u8]| keys.windows(3).any(|part| part == SCRIPT_KEY);
                    if to.local || is_own(from) || is_own(&to.keys) {
                        continue;
                    }
                    let known = all.entry((to.made, from)).or_insert((0, to));
                    known.0 |= 1 << mode;
                }
            }
            for ((_, from), (mut modes, to)) in all {
                for (which, letter, bang) in kinds {
                    let wanted = which.iter().fold(0, |all, mode| all | 1 << mode);
                    if modes & wanted != wanted {
                        continue;
                    }
                    modes &= !wanted;
                    let name = match (short, to.again) {
                        (false, true) => "map",
                        (false, false) => "noremap",
                        (true, true) => "abbreviate",
                        (true, false) => "noreabbrev",
                    };
                    let mut line = format!("{letter}{name}{bang}");
                    let marks = [
                        (own.is_some(), " <buffer>"),
                        (to.silent, " <silent>"),
                        (to.expression, " <expr>"),
                        (to.now, " <nowait>"),
                    ];
                    let marks = marks.iter().filter(|(is, _)| *is);
                    line.extend(marks.map(|(_, mark)| *mark));
                    script.extend(line.bytes());
                    script.push(b' ');
                    script.extend(typed(from, true));
                    script.push(b' ');
                    script.extend(typed(&to.keys, false));
                    script.push(b'\n');
                }
            }
        }
        script
    }
}

/// What a command of the :map or the :abbreviate family does.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MapCommand {
    short: bool,
    modes: &'static [u8],
    remove: bool,
    clear: bool,
    again: bool,
}

/// The whole name of such a command.
pub(crate) fn name_of(word: &[u8]) -> Option<&'static str> {
    let what = |name: &[u8]| command(name, false).map(|command| format!("{command:?}"));
    let wanted = what(word)?;
    let same = |name: &str| what(name.as_bytes()).is_some_and(|what| what == wanted);
    let mut names = NAMES.into_iter();
    names.find(|name| name.as_bytes().starts_with(word) && same(name))
}
/// Read the name of a command of these families, such as nnoremap or iabbrev, with the !
/// after it.
pub(crate) fn command(name: &[u8], bang: bool) -> Option<MapCommand> {
    // A name, and how short it can be.
    let is = |name: &[u8], full: &[u8], least: usize| name.len() >= least && full.starts_with(name);
    let kinds: [(&[u8], &'static [u8], [usize; 3]); 10] = [
        (b"", b"nxso", [3, 2, 3]),
        (b"n", b"n", [1, 1, 2]),
        (b"v", b"xs", [1, 1, 1]),
        (b"x", b"x", [1, 1, 1]),
        (b"s", b"s", [3, 3, 3]),
        (b"l", b"l", [1, 1, 1]),
        (b"t", b"t", [2, 2, 4]),
        (b"o", b"o", [1, 2, 1]),
        (b"i", b"i", [1, 2, 1]),
        (b"c", b"c", [1, 2, 1]),
    ];
    for (prefix, modes, [map, noremap, unmap]) in kinds {
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let modes = if bang && prefix.is_empty() {
            b"ic"
        } else {
            modes
        };
        if bang && !prefix.is_empty() {
            continue;
        }
        let map_command = |remove, clear, again| MapCommand {
            short: false,
            modes,
            remove,
            clear,
            again,
        };
        if is(rest, b"map", map) {
            return Some(map_command(false, false, true));
        }
        if is(rest, b"noremap", noremap) {
            return Some(map_command(false, false, false));
        }
        if is(rest, b"unmap", unmap) {
            return Some(map_command(true, false, false));
        }
        if is(rest, b"mapclear", 4) {
            return Some(map_command(false, true, false));
        }
    }
    let kinds: [(&[u8], &'static [u8], [usize; 3]); 3] = [
        (b"", b"ic", [2, 5, 3]),
        (b"i", b"i", [1, 5, 3]),
        (b"c", b"c", [1, 5, 3]),
    ];
    for (prefix, modes, [ab, noreab, una]) in kinds {
        let Some(rest) = name.strip_prefix(prefix).filter(|_| !bang) else {
            continue;
        };
        let short = |remove, clear, again| MapCommand {
            short: true,
            modes,
            remove,
            clear,
            again,
        };
        if is(rest, b"abclear", 3) {
            return Some(short(false, true, false));
        }
        if is(rest, b"abbreviate", ab) {
            return Some(short(false, false, true));
        }
        if is(rest, b"noreabbrev", noreab) {
            return Some(short(false, false, false));
        }
        if is(rest, b"unabbreviate", una) {
            return Some(short(true, false, false));
        }
    }
    None
}

impl Editor {
    /// Whether longer keys than these have a mapping in a mode, and the mapping of the most
    /// of the first of them, with how many it takes. With `language` those of :lmap count too.
    pub fn mapping(
        &self,
        mode: u8,
        language: bool,
        keys: &[u8],
    ) -> (bool, Option<(usize, Mapping)>) {
        let place = MODES.iter().position(|&m| m == mode);
        let places = [place, language.then_some(LETTERS)];
        let places = || places.into_iter().flatten();
        // One for the file that is edited comes before one for all.
        let own = self.maps.own.get(&self.number);
        let tables = || own.into_iter().chain([&self.maps.all]);
        let tables = || tables().flat_map(|tables| places().map(|at| &tables.maps[at]));
        // Vim's reference manual, :map-<nowait>: only one for the file that is edited does this.
        let now = own.and_then(|tables| places().find_map(|at| tables.maps[at].get(keys)));
        let longer = !now.is_some_and(|mapping| mapping.now);
        let longer = longer
            && tables().any(|table| {
                let from = table.range(keys.to_vec()..);
                let mut from = from.take_while(|(from, _)| from.starts_with(keys));
                from.any(|(from, _)| from.len() > keys.len())
            });
        let ends = (1..=keys.len()).rev();
        let found = ends.filter(|&n| whole(keys, n)).find_map(|n| {
            let mapping = tables().find_map(|table| table.get(&keys[..n]))?;
            Some((n, mapping.clone()))
        });
        (longer, found)
    }

    /// Whether the command that made a mapping made it for another mode too.
    pub fn maps_together(&self, mode: u8, keys: &[u8], mapping: &Mapping) -> bool {
        let other = self.map_of(mode, keys, true);
        other.is_some_and(|(_, other)| other.made == mapping.made)
    }

    /// Whether a key is the one of pastetoggle.
    pub fn is_paste_key(&self, key: &[u8]) -> bool {
        let value = self.value("pastetoggle");
        !value.is_empty() && self.maps.keys(value, 0) == key
    }
    /// The key that commands for windows start with in a terminal: termwinkey.
    pub fn terminal_window_key(&self) -> Vec<u8> {
        match self.value("termwinkey") {
            b"" => vec![b'W' & 31],
            value => self.maps.keys(value, 0),
        }
    }
    /// The keys that a text stands for.
    pub(crate) fn mapped_keys(&self, text: &[u8]) -> Vec<u8> {
        self.maps.keys(text, self.script)
    }
    /// The keys that a mapping or a menu types.
    pub(crate) fn typed_keys(&self, text: &[u8]) -> Vec<u8> {
        self.maps.typed_keys(text, self.script)
    }
    /// The keys and the mapping of a mode that starts with some keys, or that is for them alone.
    pub(crate) fn map_of(&self, mode: u8, keys: &[u8], exact: bool) -> Option<(Vec<u8>, &Mapping)> {
        let table = MODES.iter().position(|&m| m == mode)?;
        let own = self.maps.own.get(&self.number);
        let mut tables = own.into_iter().chain([&self.maps.all]);
        tables.find_map(|tables| {
            let table = &tables.maps[table];
            if exact {
                return Some((keys.to_vec(), table.get(keys)?));
            }
            // Vim's reference manual, mapcheck(): one that the keys start with counts too.
            let fits =
                |(from, _): &(&Vec<u8>, &Mapping)| from.starts_with(keys) || keys.starts_with(from);
            table.iter().find(fits).map(|(from, to)| (from.clone(), to))
        })
    }
    /// Whether a mapping of a mode types some keys.
    pub(crate) fn maps_to(&self, mode: u8, text: &[u8]) -> bool {
        let Some(table) = MODES.iter().position(|&m| m == mode) else {
            return false;
        };
        let keys = self.mapped_keys(text);
        let own = self.maps.own.get(&self.number);
        let mut tables = own.into_iter().chain([&self.maps.all]);
        tables.any(|tables| {
            let mut all = tables.maps[table].values();
            all.any(|to| to.keys.windows(keys.len().max(1)).any(|part| part == keys))
        })
    }
    /// What a mapping with <expr> types now. It changes no text.
    pub fn keys_of(&mut self, mapping: &Mapping, out: &mut dyn Write) -> Result<Vec<u8>> {
        // The name of a function of the script is a text here, and no key.
        let mut expression = Vec::new();
        let mut rest = &mapping.keys[..];
        while let Some((&b, tail)) = rest.split_first() {
            match rest.strip_prefix(SCRIPT_KEY) {
                Some(after) => {
                    expression.extend(b"<SNR>");
                    rest = after;
                }
                None => {
                    expression.push(b);
                    rest = tail;
                }
            }
        }
        let script = std::mem::replace(&mut self.script, mapping.script);
        let new = self.speak_as(mapping.script);
        let place = (self.buffer.dot, self.cursor, self.typed, self.went);
        let moved = self.moved;
        let result = self
            .locked(Lock::Keys, |editor| editor.whole_value(&expression, out))
            .and_then(|value| value.laid());
        (self.buffer.dot, self.cursor, self.typed, self.went) = place;
        self.moved = moved;
        self.speak(new);
        self.script = script;
        let said = self.say_pending(out);
        match result {
            Err(super::script::THROWN) if self.trying == 0 => {
                self.report_thrown(out).map(|()| Vec::new())
            }
            result => said.and(result),
        }
    }

    /// What a word is short for: in insert mode, or on the command line.
    pub fn abbreviation(&self, command: bool, word: &[u8]) -> Option<Mapping> {
        let own = self.maps.own.get(&self.number);
        let mut tables = own.into_iter().chain([&self.maps.all]);
        tables.find_map(|tables| tables.short[usize::from(command)].get(word).cloned())
    }

    pub(crate) fn map_command(
        &mut self,
        how: MapCommand,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        const TABLE: &str = "No such mode";
        let mut s = args.trim_ascii_start();
        let (mut silent, mut own, mut unique) = (false, false, false);
        let (mut expression, mut local, mut now) = (false, false, false);
        while s.starts_with(b"<") {
            let end = s.iter().position(|&b| b == b'>').map_or(0, |at| at + 1);
            let argument = s[..end].to_ascii_lowercase();
            silent |= argument == b"<silent>";
            own |= argument == b"<buffer>";
            unique |= argument == b"<unique>";
            expression |= argument == b"<expr>";
            local |= argument == b"<script>";
            now |= argument == b"<nowait>";
            match &argument[..] {
                b"<silent>" | b"<nowait>" | b"<special>" | b"<buffer>" | b"<unique>"
                | b"<expr>" | b"<script>" => {
                    s = s[end..].trim_ascii_start();
                }
                _ => break,
            }
        }
        let place = |mode: &u8| {
            if how.short {
                Some(usize::from(*mode == b'c'))
            } else {
                MODES.iter().position(|m| m == mode)
            }
        };
        let places: Vec<usize> = how.modes.iter().filter_map(place).collect();
        let end = s.iter().position(|b| matches!(b, b' ' | b'\t'));
        let (from, to) = s.split_at(end.unwrap_or(s.len()));
        let typed = from;
        let script = self.script;
        let (from, to) = (self.maps.keys(from, script), to.trim_ascii_start());
        let keys = Mapping {
            keys: self.maps.typed_keys(to, script),
            text: to.to_vec(),
            again: how.again,
            local,
            silent,
            expression,
            now,
            script,
            row: self.sources.last().map_or(0, |source| source.row),
            made: self.maps.made,
        };
        self.maps.made += 1;
        let number = self.number;
        let whole = self.maps.keys(s.trim_ascii_end(), script);
        let tables = match own {
            true => self.maps.own.entry(number).or_default(),
            false => &mut self.maps.all,
        };
        let tables = tables.of_mut(how.short);
        if how.clear {
            for place in places {
                tables[place].clear();
            }
            return Ok(());
        }
        if how.remove {
            let mut known = false;
            for &place in &places {
                let table = tables.get_mut(place).ok_or(TABLE)?;
                known |= table.remove(&from).is_some();
            }
            if !known {
                // The name can also have become its keys as it was typed.
                for &place in &places {
                    let before = tables[place].len();
                    tables[place].retain(|_, to| to.keys != whole);
                    known |= tables[place].len() < before;
                }
            }
            return match (known, how.short) {
                (true, _) => Ok(()),
                (false, false) => Err("No such mapping"),
                (false, true) => Err("No such abbreviation"),
            };
        }
        if to.is_empty() {
            return self.show_maps(how, own, &places, &from, out);
        }
        let has = |tables: &[Table]| places.iter().any(|&at| tables[at].contains_key(&from));
        if unique && has(&tables[..]) {
            return Err(self.blame(typed, if how.short { KNOWN_SHORT } else { KNOWN_KEYS }));
        }
        if unique && own && has(&self.maps.all.of(how.short)[..]) {
            let known = if how.short { GLOBAL_SHORT } else { GLOBAL_KEYS };
            return Err(self.blame(typed, known));
        }
        let tables = match own {
            true => self.maps.own.entry(number).or_default(),
            false => &mut self.maps.all,
        };
        let tables = tables.of_mut(how.short);
        for place in places.iter().copied() {
            // Measured: it takes the place of an older one only in all of that one's modes.
            let old = tables[place].get(&from).map(|old| old.made);
            let left = |at: usize| {
                let there = tables[at].get(&from).map(|other| other.made);
                there == old && !places.contains(&at)
            };
            let old = old.filter(|_| !(0..tables.len()).any(left));
            let made = old.unwrap_or(keys.made);
            let table = &mut tables[place];
            let keys = Mapping {
                made,
                ..keys.clone()
            };
            table.insert(from.clone(), keys);
        }
        Ok(())
    }

    fn show_maps(
        &self,
        how: MapCommand,
        own: bool,
        places: &[usize],
        start: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let shows = |line: &[u8]| self.sifts(line);
        let mut found = false;
        if let Some(tables) = self.maps.own.get(&self.number) {
            found = show_tables(how, tables.of(how.short), b'@', places, start, &shows, out)?;
        }
        if !own {
            found |= show_tables(
                how,
                self.maps.all.of(how.short),
                b' ',
                places,
                start,
                &shows,
                out,
            )?;
        }
        if found {
            return Ok(());
        }
        let what: &[u8] = if how.short {
            b"No abbreviation found\n"
        } else {
            b"No mapping found\n"
        };
        out.write_all(what).map_err(|_| WRITE)
    }
}

/// Whether a piece of encoded keys can end at a place, and not inside a special key.
fn whole(keys: &[u8], at: usize) -> bool {
    let mut end = 0;
    while end < at {
        end += if keys[end] == 0x80 { 3 } else { 1 };
    }
    end == at
}

/// List what some of the tables have. Returns whether that was anything.
fn show_tables(
    how: MapCommand,
    tables: &[Table],
    mark: u8,
    places: &[usize],
    start: &[u8],
    shows: &dyn Fn(&[u8]) -> bool,
    out: &mut dyn Write,
) -> Result<bool> {
    let names = if how.short { &b"ic"[..] } else { MODES };
    // Measured: the newest comes first, of all abbreviations, or of the mappings with one
    // first key.
    let mut lines: BTreeMap<_, Vec<u8>> = BTreeMap::new();
    for (place, table) in tables.iter().enumerate() {
        for (from, to) in table {
            // One command made all that have its number, and is listed for all its modes.
            let listed = places.iter().filter_map(|&place| tables[place].get(from));
            if from.starts_with(start) && listed.into_iter().any(|one| one.made == to.made) {
                let first = from.first().filter(|_| !how.short);
                let mark = match (to.local, to.again) {
                    (true, _) => b'&',
                    (_, true) => b' ',
                    _ => b'*',
                };
                let key = (first, Reverse(to.made), &from[..], to.shown(), mark);
                lines.entry(key).or_default().push(names[place]);
            }
        }
    }
    let any = !lines.is_empty();
    for ((_, _, from, to, again), modes) in lines {
        let mut line = listed::signs(&modes).into_bytes();
        line.resize(3, b' ');
        line.extend(shown(from));
        line.resize(line.len().max(15), b' ');
        line.extend([again, mark]);
        line.extend(to);
        line.push(b'\n');
        if shows(&line) {
            out.write_all(&seen(&line)).map_err(|_| WRITE)?;
        }
    }
    Ok(any)
}
