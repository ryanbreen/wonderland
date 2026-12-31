//! The reader's keys and the names of its commands. They are those that the manual of the
//! reference names, and that its help window lists.
use bu_screen::Key;

pub const KEYS: &str = "\
Keys in Info

Moving in a node
  SPC, PageDown     forward one screen, and then to the next node
  DEL, PageUp       back one screen, and then to the node before
  C-v, M-v          forward or back one screen in this node
  Down, C-n         down a line
  Up, C-p           up a line
  Right, C-f        forward a character
  Left, C-b         back a character
  M-f, M-b          forward or back a word
  C-a, C-e          start or end of the line
  b, Home, M-<      start of the node
  e, End, M->       end of the node
  M-r               middle of the window
  C-u 5, M-5        before a key above, or TAB, ], or [, that many times;
                    a screen is then that many lines, and - goes the other way

Going to other nodes
  n, p, u, U        Next, Prev, and Up, as the first line names them
  ], [              next or previous node in the order of the manual
  t, T, <, >        top, first, and last node of the manual
  d                 the menu of manuals
  l, L              back to the node before, where you left it
  g                 a node by name, such as Top or (manual)Node
  G                 through menus, by entries with commas between them
  O                 the node on how to run a program

Menus and cross references
  TAB, M-TAB        next or previous entry or reference
  RET               follow the one on this line
  1 to 9, 0         follow that entry in the menu, or the last one
  m                 follow a menu entry by name
  f, r              follow a cross reference by name

Searching
  C-s, C-r          search forward or back as you type; again for the next match
  /, s              search the manual for a regular expression
  ?                 search back
  S                 search with capitals and small letters distinct
  }, {              next or previous match
  R                 use plain text in place of regular expressions, or go back
  M-/, M-}, M-{     search this node and all below it, and the next or
                    previous match
  i                 find an entry in the index
  ,                 next entry in the index
  I                 make a menu of the entries that match

Windows
  C-x 2             two windows in place of this one
  C-x o             go to the next window
  C-x 0, C-x 1      close this window, or all of the others
  C-x ^             a line more for this window; C-u -1 C-x ^ takes one away
  C-x t             the same number of lines for each
  M-C-v             forward one screen in the next window
  M-C-f             show the footnotes of this node, or close them
  C-x w             cut long lines, or fold them

Files and nodes
  C-x C-f           the whole file of a manual, by name
  C-x C-b, C-x b    the nodes that you have seen, and one of them by name
  C-x f             with --all, the list of manuals

Other
  H                 this list, or close it
  h                 the tutorial of Info, if it is there
  M-x               a command by name, such as describe-key or print-node
  =                 the manual's file, and the cursor's line
  C-l               draw the screen again
  C-g               give up an answer
  q                 close this window, or quit when there is no other
  C-x C-c           quit

In an answer, TAB completes a name, and a second TAB lists what there is.
";

pub const VI_KEYS: &str = "
With --vi-keys, these keys differ
  5                 a number before a key is its count
  j, k              down or up a line
  e, C-e, C-n, RET, Down
                    move the window down a line
  y, C-y, C-p, C-k, Up
                    move the window up a line
  f, C-f, Right     forward one screen in this node
  b, C-b, Left      back one screen in this node
  d, C-d, u, C-u    forward or back half a screen
  M-b, M-e          start or end of the node
  g, G              first or last node of the manual
  C-x n, C-x u      Next and Up; p is Prev
  C-x g             a node by name
  ', l              back to the node before
  M-t, M-d          top node, and the menu of manuals
  M-1 to M-9, M-0   follow an entry in the menu
  M-m, M-f, C-x r   follow a menu entry or a cross reference by name
  M-g, C-x RET      follow the entry or reference on this line
  n, N              next or previous match
  M-n, M-/          search; M-N and M-? search back
  C-x i, C-x ,      find an entry in the index, and the next one
  M-I               make a menu of the entries that match
  I, C-x O          the node on how to run a program
  r                 draw the screen again
  C-g               the manual's file, and the cursor's line
  E, :e, :a         a whole file, and the list of --all
  Q, :q, ZZ         as q
";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    /// The cursor, down or up, and on to other nodes.
    Line(bool),
    /// The window, a line, and on to other nodes.
    Scroll(bool),
    Character(bool),
    Word(bool),
    LineStart,
    LineEnd,
    Start,
    End,
    Middle,
    /// Screens, and on to other nodes.
    Read(bool),
    /// Screens in this node.
    Screen(bool),
    Half(bool),
    Next,
    Prev,
    Up,
    Forward,
    Back,
    Top,
    First,
    Final,
    Directory,
    History,
    Link(bool),
    Select,
    Digit(usize),
    Match(bool),
    Literal,
    NextEntry,
    Help,
    Redraw,
    Abort,
    /// Close the window, or leave when it is the only one.
    Quit,
    Leave,
    Ask(Question),
    /// The search that goes on with each letter.
    Typed {
        back: bool,
    },
    Status,
    Delete,
    Split,
    /// The next window, or the one before.
    Window(bool),
    Alone,
    Grow,
    Tile,
    /// The window that C-x o goes to, a screen forward or back.
    Other(bool),
    Footnotes,
    Visited,
    Wrap,
    Manuals,
    Tutorial,
    FindMenu,
    VisitMenu,
    Unmark,
    Tree(bool),
    Print,
    Version,
    /// Screens as before, but a count holds for later ones too.
    Keep {
        back: bool,
        on: bool,
    },
    DescribeKey,
    /// A command that has a meaning only as a key.
    Nothing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Question {
    Menu,
    Reference,
    Node,
    Sequence,
    Program,
    Index,
    IndexMenu,
    Search {
        back: bool,
        exact: bool,
    },
    Tree {
        back: bool,
    },
    Apropos,
    Command,
    DescribeCommand,
    DescribeVariable,
    WhereIs,
    Variable,
    /// The value for the variable with this number.
    Value(usize),
    Visited,
    File,
    Manpage,
    Height,
}

/// What came before a key: ESC, C-x, or, with --vi-keys, a colon or Z.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Prefix {
    #[default]
    None,
    Meta,
    Control,
    Colon,
    Zed,
}

pub fn command(prefix: Prefix, key: &Key, vi: bool) -> Option<Command> {
    use Command::*;
    let search = |back, exact| Ask(Question::Search { back, exact });
    if prefix == Prefix::None {
        let named = match key {
            Key::Up if vi => Some(Scroll(false)),
            Key::Down | Key::Enter if vi => Some(Scroll(true)),
            Key::Left if vi => Some(Screen(false)),
            Key::Right if vi => Some(Screen(true)),
            Key::Up => Some(Line(false)),
            Key::Down => Some(Line(true)),
            Key::Left => Some(Character(false)),
            Key::Right => Some(Character(true)),
            Key::Home => Some(Start),
            Key::End => Some(End),
            Key::PageUp | Key::Backspace | Key::Delete => Some(Read(false)),
            Key::PageDown => Some(Read(true)),
            Key::Enter => Some(Select),
            Key::Modified(inner, 1) if **inner == Key::Byte(b'\t') => Some(Link(false)),
            _ => None,
        };
        if named.is_some() {
            return named;
        }
    }
    if prefix == Prefix::Meta {
        let named = match key {
            Key::PageUp => Some(Other(false)),
            Key::PageDown => Some(Other(true)),
            Key::Backspace | Key::Delete if vi => Some(Other(false)),
            Key::Right if vi => Some(Ask(Question::Reference)),
            Key::Left if vi => Some(Start),
            Key::Right => Some(Word(true)),
            Key::Left => Some(Word(false)),
            _ => None,
        };
        if named.is_some() {
            return named;
        }
    }
    let byte = match key {
        Key::Byte(byte) => *byte,
        Key::Enter => b'\n',
        _ => return None,
    };
    let digit = |byte: u8| Digit(usize::from(byte - b'0'));
    let found = match (prefix, byte) {
        (Prefix::Colon, b'q' | b'Q') | (Prefix::Zed, b'Z') => Quit,
        (Prefix::Colon, b'e') => Ask(Question::File),
        (Prefix::Colon, b'a') => Manuals,
        (Prefix::Colon | Prefix::Zed, _) => return None,
        (Prefix::Control, 3) => Leave,
        (Prefix::Control, 2) => Visited,
        (Prefix::Control, 6 | 22) => Ask(Question::File),
        (Prefix::Control, b'0') => Delete,
        (Prefix::Control, b'1') => Alone,
        (Prefix::Control, b'2') => Split,
        (Prefix::Control, b'^') => Grow,
        (Prefix::Control, b'b') => Ask(Question::Visited),
        (Prefix::Control, b'f') => Manuals,
        (Prefix::Control, b'o') => Window(true),
        (Prefix::Control, b't') => Tile,
        (Prefix::Control, b'w') => Wrap,
        (Prefix::Meta, 22) => Other(true),
        (Prefix::Meta, 6) => Footnotes,
        (Prefix::Meta, b'x') => Ask(Question::Command),
        (Prefix::Control | Prefix::Meta, 7) => Abort,
        (Prefix::Control, b'\n') if vi => Select,
        (Prefix::Control, b'n') if vi => Next,
        (Prefix::Control, b'p') if vi => Prev,
        (Prefix::Control, b'u') if vi => Up,
        (Prefix::Control, b'g') if vi => Ask(Question::Node),
        (Prefix::Control, b'i') if vi => Ask(Question::Index),
        (Prefix::Control, b',') if vi => NextEntry,
        (Prefix::Control, b'r') if vi => Ask(Question::Reference),
        (Prefix::Control, b'O' | b'I') if vi => Ask(Question::Program),
        (Prefix::Control, b'n') => Match(true),
        (Prefix::Control, b'N') => Match(false),
        (Prefix::Control, _) => return None,
        (Prefix::Meta, b'\t') => Link(false),
        (Prefix::Meta, b'<') => Start,
        (Prefix::Meta, b'>') => End,
        (Prefix::Meta, b'v') => Screen(false),
        (Prefix::Meta, b' ') if vi => Screen(true),
        (Prefix::Meta, b'b') if vi => Start,
        (Prefix::Meta, b'e') if vi => End,
        (Prefix::Meta, b'd') if vi => Directory,
        (Prefix::Meta, b't') if vi => Top,
        (Prefix::Meta, b'm') if vi => Ask(Question::Menu),
        (Prefix::Meta, b'f') if vi => Ask(Question::Reference),
        (Prefix::Meta, b'I') if vi => Ask(Question::IndexMenu),
        (Prefix::Meta, b'g') if vi => Select,
        (Prefix::Meta, b'h') if vi => Tutorial,
        (Prefix::Meta, b'n' | b'/') if vi => search(false, false),
        (Prefix::Meta, b'N' | b'?') if vi => search(true, false),
        (Prefix::Meta, b'0'..=b'9') if vi => digit(byte),
        (Prefix::Meta, b'r') if vi => Typed { back: true },
        (Prefix::Meta, b's') if vi => Typed { back: false },
        (Prefix::Meta, b'/') => Ask(Question::Tree { back: false }),
        (Prefix::Meta, b'}') => Tree(true),
        (Prefix::Meta, b'{') => Tree(false),
        (Prefix::Meta, b'f') if !vi => Word(true),
        (Prefix::Meta, b'b') => Word(false),
        (Prefix::Meta, b'r') if !vi => Middle,
        (Prefix::Meta, _) => return None,
        (_, b'j') if vi => Line(true),
        (_, b'k') if vi => Line(false),
        (_, b'e' | 5 | 14 | b'\n') if vi => Scroll(true),
        (_, b'y' | 25 | 11 | 16) if vi => Scroll(false),
        (_, b'f' | b'F' | 6) if vi => Screen(true),
        (_, b'b' | 2) if vi => Screen(false),
        (_, b'd' | 4) if vi => Half(true),
        (_, b'u' | b'U' | 21) if vi => Half(false),
        (_, b'g') if vi => First,
        (_, b'G') if vi => Final,
        (_, b'n') if vi => Match(true),
        (_, b'N') if vi => Match(false),
        (_, b'\'') if vi => History,
        (_, b'I') if vi => Ask(Question::Program),
        (_, b'r' | 18) if vi => Redraw,
        (_, b'=') if vi => return None,
        (_, b'Q') if vi => Quit,
        (_, 7) if vi => Status,
        (_, 3) if vi => Abort,
        (_, b'E') if vi => Ask(Question::File),
        (_, b'z') if vi => Keep {
            back: false,
            on: false,
        },
        (_, b'w') if vi => Keep {
            back: true,
            on: false,
        },
        (_, b' ') => Read(true),
        (_, 8) => Read(false),
        (_, 22) => Screen(true),
        (_, 14) => Line(true),
        (_, 16) => Line(false),
        (_, 6) => Character(true),
        (_, 2) => Character(false),
        (_, 1) => LineStart,
        (_, 5) => LineEnd,
        (_, b'b') => Start,
        (_, b'e') => End,
        (_, b'n') => Next,
        (_, b'p') => Prev,
        (_, b'u' | b'U') => Up,
        (_, b']') => Forward,
        (_, b'[') => Back,
        (_, b't' | b'T') => Top,
        (_, b'<') => First,
        (_, b'>') => Final,
        (_, b'd') => Directory,
        (_, b'l' | b'L') => History,
        (_, b'\t') => Link(true),
        (_, b'\n') => Select,
        (_, b'0'..=b'9') => digit(byte),
        (_, b'm') => Ask(Question::Menu),
        (_, b'f' | b'r') => Ask(Question::Reference),
        (_, b'g') => Ask(Question::Node),
        (_, b'G') => Ask(Question::Sequence),
        (_, b'O') => Ask(Question::Program),
        (_, b'i') => Ask(Question::Index),
        (_, b'I') => Ask(Question::IndexMenu),
        (_, b',') => NextEntry,
        (_, b'/' | b's') => search(false, false),
        (_, b'?') => search(true, false),
        (_, b'S') => search(false, true),
        (_, b'}') => Match(true),
        (_, b'{') => Match(false),
        (_, 19) => Typed { back: false },
        (_, 18) => Typed { back: true },
        (_, b'R') => Literal,
        (_, b'=') => Status,
        (_, b'x') => Delete,
        (_, b'H') => Help,
        (_, b'h') => Tutorial,
        (_, 12) => Redraw,
        (_, 7) => Abort,
        (_, b'q') => Quit,
        _ => return None,
    };
    Some(found)
}

/// A number that is typed before a command: after C-u, after ESC, or, with --vi-keys, by itself.
#[derive(Default)]
pub struct Count {
    open: bool,
    negative: bool,
    digits: Option<i64>,
    fours: u32,
}

impl Count {
    /// Whether a key belongs to the number.
    pub fn take(&mut self, prefix: Prefix, key: &Key, vi: bool) -> bool {
        let starts = match prefix {
            Prefix::None => self.open || vi,
            Prefix::Meta => !vi,
            _ => false,
        };
        match key {
            Key::Byte(21) if !vi && prefix == Prefix::None => {
                self.fours += 1;
            }
            Key::Byte(b'-') if starts && self.digits.is_none() => {
                self.negative = !self.negative;
                self.fours = 0;
            }
            Key::Byte(digit @ b'0'..=b'9') if starts => {
                if self.digits.is_none() {
                    self.fours = 0;
                }
                let digit = i64::from(digit - b'0');
                let digits = self.digits.unwrap_or(0).saturating_mul(10);
                self.digits = Some(digits.saturating_add(digit));
            }
            _ => return false,
        }
        self.open = true;
        true
    }

    pub fn number(&self) -> Option<i64> {
        let all = self.digits.unwrap_or(1);
        let all = all.saturating_mul(4_i64.saturating_pow(self.fours));
        self.open.then_some(if self.negative { -all } else { all })
    }
}

/// The names of the commands, for M-x and for a file of keys, and what each does.
pub const NAMES: &[(&str, Command, &str)] = &[
    ("abort-key", Command::Abort, "Give up what goes on"),
    (
        "add-digit-to-numeric-arg",
        Command::Nothing,
        "Begin the count of the next command, or go on with it",
    ),
    (
        "all-files",
        Command::Manuals,
        "Show the list of manuals that --all found",
    ),
    (
        "backward-char",
        Command::Character(false),
        "Go back a character",
    ),
    ("backward-word", Command::Word(false), "Go back a word"),
    (
        "beginning-of-line",
        Command::LineStart,
        "Go to the start of the line",
    ),
    (
        "beginning-of-node",
        Command::Start,
        "Go to the start of the node",
    ),
    (
        "clear-search",
        Command::Unmark,
        "Take the marks off the matches of the last search",
    ),
    ("delete-window", Command::Delete, "Close this window"),
    (
        "describe-command",
        Command::Ask(Question::DescribeCommand),
        "Tell what a command does",
    ),
    (
        "describe-key",
        Command::DescribeKey,
        "Tell which command a key stands for",
    ),
    (
        "describe-variable",
        Command::Ask(Question::DescribeVariable),
        "Tell the value of a variable, and what it is for",
    ),
    ("dir-node", Command::Directory, "Go to the menu of manuals"),
    (
        "display-file-info",
        Command::Status,
        "Tell the manual's file, and the line of the cursor",
    ),
    (
        "do-lowercase-version",
        Command::Nothing,
        "Stand for the small letter of a key",
    ),
    (
        "down-line",
        Command::Scroll(true),
        "Move the window down a line",
    ),
    ("end-of-line", Command::LineEnd, "Go to the end of the line"),
    ("end-of-node", Command::End, "Go to the end of the node"),
    (
        "execute-command",
        Command::Ask(Question::Command),
        "Run a command by its name",
    ),
    (
        "find-menu",
        Command::FindMenu,
        "Go to the menu of this node",
    ),
    (
        "first-node",
        Command::First,
        "Go to the first node of the manual, or to the one with the number of the count",
    ),
    (
        "forward-char",
        Command::Character(true),
        "Go forward a character",
    ),
    ("forward-word", Command::Word(true), "Go forward a word"),
    (
        "get-help-window",
        Command::Help,
        "Show the list of keys, or close it",
    ),
    (
        "get-info-help-node",
        Command::Tutorial,
        "Go to the tutorial of Info",
    ),
    (
        "global-next-node",
        Command::Forward,
        "Go to the next node in the order of the manual",
    ),
    (
        "global-prev-node",
        Command::Back,
        "Go to the node before in the order of the manual",
    ),
    (
        "goto-invocation-node",
        Command::Ask(Question::Program),
        "Go to the node on how to run a program",
    ),
    (
        "goto-node",
        Command::Ask(Question::Node),
        "Go to a node by its name",
    ),
    (
        "grow-window",
        Command::Grow,
        "Give this window more lines, or fewer with a count below 0",
    ),
    (
        "history-node",
        Command::History,
        "Go back to the node that this window showed before",
    ),
    (
        "index-apropos",
        Command::Ask(Question::Apropos),
        "Make a menu of the index entries with a text, from all manuals",
    ),
    (
        "index-search",
        Command::Ask(Question::Index),
        "Go to what the index has for a text",
    ),
    (
        "info-version",
        Command::Version,
        "Tell the version of this program",
    ),
    (
        "isearch-backward",
        Command::Typed { back: true },
        "Search back while a text is typed",
    ),
    (
        "isearch-forward",
        Command::Typed { back: false },
        "Search forward while a text is typed",
    ),
    (
        "keep-one-window",
        Command::Alone,
        "Close all windows but this one",
    ),
    (
        "last-menu-item",
        Command::Digit(0),
        "Follow the last entry of the menu",
    ),
    (
        "last-node",
        Command::Final,
        "Go to the last node of the manual, or to the one with the number of the count",
    ),
    (
        "list-visited-nodes",
        Command::Visited,
        "Make a menu of the nodes that were on view",
    ),
    ("man", Command::Ask(Question::Manpage), "Show a manual page"),
    (
        "menu-digit",
        Command::Digit(1),
        "Follow the entry of the menu with the number of the key",
    ),
    (
        "menu-item",
        Command::Ask(Question::Menu),
        "Follow an entry of the menu by its name",
    ),
    (
        "menu-sequence",
        Command::Ask(Question::Sequence),
        "Follow several entries, from menu to menu",
    ),
    (
        "move-to-next-xref",
        Command::Link(true),
        "Go to the next entry or reference",
    ),
    (
        "move-to-prev-xref",
        Command::Link(false),
        "Go to the entry or reference before",
    ),
    (
        "move-to-window-line",
        Command::Middle,
        "Go to the middle of the window, or to the line of the count",
    ),
    (
        "next-index-match",
        Command::NextEntry,
        "Go to the next entry that the search in the index found",
    ),
    ("next-line", Command::Line(true), "Go down a line"),
    (
        "next-node",
        Command::Next,
        "Go to the node that this one calls Next",
    ),
    (
        "next-window",
        Command::Window(true),
        "Go to the next window",
    ),
    ("prev-line", Command::Line(false), "Go up a line"),
    (
        "prev-node",
        Command::Prev,
        "Go to the node that this one calls Prev",
    ),
    (
        "prev-window",
        Command::Window(false),
        "Go to the window before",
    ),
    (
        "print-node",
        Command::Print,
        "Send this node to the printer, or to the command in INFO_PRINT_COMMAND",
    ),
    (
        "quit",
        Command::Quit,
        "Close this window, or leave when there is no other",
    ),
    (
        "redraw-display",
        Command::Redraw,
        "Draw the screen again, or put the cursor on the line of the count",
    ),
    (
        "scroll-backward",
        Command::Read(false),
        "Move back a screen, and on to the node before",
    ),
    (
        "scroll-backward-page-only",
        Command::Screen(false),
        "Move back a screen in this node",
    ),
    (
        "scroll-backward-page-only-set-window",
        Command::Keep {
            back: true,
            on: false,
        },
        "Move back a screen in this node, and keep the count for later ones",
    ),
    (
        "scroll-backward-set-window",
        Command::Keep {
            back: true,
            on: true,
        },
        "Move back a screen, and keep the count for later ones",
    ),
    (
        "scroll-forward",
        Command::Read(true),
        "Move forward a screen, and on to the next node",
    ),
    (
        "scroll-forward-page-only",
        Command::Screen(true),
        "Move forward a screen in this node",
    ),
    (
        "scroll-forward-page-only-set-window",
        Command::Keep {
            back: false,
            on: false,
        },
        "Move forward a screen in this node, and keep the count for later ones",
    ),
    (
        "scroll-forward-set-window",
        Command::Keep {
            back: false,
            on: true,
        },
        "Move forward a screen, and keep the count for later ones",
    ),
    (
        "scroll-half-screen-down",
        Command::Half(true),
        "Move forward half a screen",
    ),
    (
        "scroll-half-screen-up",
        Command::Half(false),
        "Move back half a screen",
    ),
    (
        "scroll-other-window",
        Command::Other(true),
        "Move forward a screen in the next window",
    ),
    (
        "scroll-other-window-backward",
        Command::Other(false),
        "Move back a screen in the next window",
    ),
    (
        "search",
        Command::Ask(Question::Search {
            back: false,
            exact: false,
        }),
        "Search the manual",
    ),
    (
        "search-backward",
        Command::Ask(Question::Search {
            back: true,
            exact: false,
        }),
        "Search the manual back from here",
    ),
    (
        "search-case-sensitively",
        Command::Ask(Question::Search {
            back: false,
            exact: true,
        }),
        "Search with capitals and small letters distinct",
    ),
    ("search-next", Command::Match(true), "Go to the next match"),
    (
        "search-previous",
        Command::Match(false),
        "Go to the match before",
    ),
    (
        "select-reference-this-line",
        Command::Select,
        "Follow the entry or reference on this line",
    ),
    (
        "select-visited-node",
        Command::Ask(Question::Visited),
        "Go to a node that was on view, by its name",
    ),
    (
        "set-screen-height",
        Command::Ask(Question::Height),
        "Use a part of the screen",
    ),
    (
        "set-variable",
        Command::Ask(Question::Variable),
        "Give a variable another value",
    ),
    (
        "show-footnotes",
        Command::Footnotes,
        "Show the footnotes of this node in a window, or close it",
    ),
    (
        "split-window",
        Command::Split,
        "Make two windows of this one",
    ),
    (
        "tile-windows",
        Command::Tile,
        "Give each window the same number of lines",
    ),
    (
        "toggle-regexp",
        Command::Literal,
        "Search for plain text, or for regular expressions again",
    ),
    (
        "toggle-wrap",
        Command::Wrap,
        "Cut the long lines of this window, or fold them again",
    ),
    ("top-node", Command::Top, "Go to the top node of the manual"),
    (
        "tree-search",
        Command::Ask(Question::Tree { back: false }),
        "Search this node, and all that its menus lead to",
    ),
    (
        "tree-search-next",
        Command::Tree(true),
        "Go to the next match of that search",
    ),
    (
        "tree-search-previous",
        Command::Tree(false),
        "Go to the match before of that search",
    ),
    (
        "universal-argument",
        Command::Nothing,
        "Begin the count of the next command, or take it four times",
    ),
    (
        "up-line",
        Command::Scroll(false),
        "Move the window up a line",
    ),
    (
        "up-node",
        Command::Up,
        "Go to the node that this one calls Up",
    ),
    (
        "view-file",
        Command::Ask(Question::File),
        "Show the whole file of a manual",
    ),
    (
        "virtual-index",
        Command::Ask(Question::IndexMenu),
        "Make a menu of the index entries with a text",
    ),
    (
        "visit-menu",
        Command::VisitMenu,
        "Show each node of this menu in a window of its own",
    ),
    (
        "where-is",
        Command::Ask(Question::WhereIs),
        "Tell the key of a command",
    ),
    (
        "xref-item",
        Command::Ask(Question::Reference),
        "Follow a cross reference by its name",
    ),
];

/// What a key does in an answer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Edit {
    Abort,
    Accept,
    Back,
    BackWord,
    Complete,
    Delete,
    End,
    Forward,
    ForwardWord,
    Kill,
    KillBack,
    KillBackWord,
    KillWord,
    List,
    Quote,
    Rubout,
    Scroll,
    Start,
    Swap,
    Tab,
    Yank,
    YankPop,
}

/// The commands of an answer: their names, and what each does.
pub const EDITS: &[(&str, Edit, &str)] = &[
    ("echo-area-abort", Edit::Abort, "Give up the answer"),
    ("echo-area-backward", Edit::Back, "Go back a character"),
    (
        "echo-area-backward-kill-line",
        Edit::KillBack,
        "Cut from the start of the line to the cursor",
    ),
    (
        "echo-area-backward-kill-word",
        Edit::KillBackWord,
        "Cut the word before the cursor",
    ),
    ("echo-area-backward-word", Edit::BackWord, "Go back a word"),
    (
        "echo-area-beg-of-line",
        Edit::Start,
        "Go to the start of the line",
    ),
    ("echo-area-complete", Edit::Complete, "Complete a name"),
    (
        "echo-area-delete",
        Edit::Delete,
        "Delete the character at the cursor",
    ),
    (
        "echo-area-end-of-line",
        Edit::End,
        "Go to the end of the line",
    ),
    ("echo-area-forward", Edit::Forward, "Go forward a character"),
    (
        "echo-area-forward-word",
        Edit::ForwardWord,
        "Go forward a word",
    ),
    (
        "echo-area-kill-line",
        Edit::Kill,
        "Cut from the cursor to the end of the line",
    ),
    (
        "echo-area-kill-word",
        Edit::KillWord,
        "Cut the word after the cursor",
    ),
    ("echo-area-newline", Edit::Accept, "Take the answer"),
    (
        "echo-area-possible-completions",
        Edit::List,
        "List the names that complete the answer",
    ),
    (
        "echo-area-quoted-insert",
        Edit::Quote,
        "Take the next key as it is",
    ),
    (
        "echo-area-rubout",
        Edit::Rubout,
        "Delete the character before the cursor",
    ),
    (
        "echo-area-scroll-completions-window",
        Edit::Scroll,
        "Move forward in the list of names",
    ),
    ("echo-area-tab-insert", Edit::Tab, "Write a tab"),
    (
        "echo-area-transpose-chars",
        Edit::Swap,
        "Swap the characters around the cursor",
    ),
    ("echo-area-yank", Edit::Yank, "Write what was cut last"),
    (
        "echo-area-yank-pop",
        Edit::YankPop,
        "Write what was cut before that in its place",
    ),
];

/// What a command is for, by its name.
pub fn purpose(name: &str) -> Option<&'static str> {
    let commands = NAMES.iter().map(|(n, _, what)| (n, what));
    let edits = EDITS.iter().map(|(n, _, what)| (n, what));
    commands
        .chain(edits)
        .find(|(n, _)| **n == name)
        .map(|(_, what)| *what)
}

/// What keys lead to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Look<T> {
    Found(T),
    /// More keys can follow.
    Open,
    None,
}

/// The keys for one place, from a file: each has a command, or none if the file turns the
/// keys off.
#[derive(Debug)]
pub struct Own<T> {
    pub keys: Vec<(Vec<Key>, Option<T>)>,
    /// Whether the usual keys are gone.
    pub alone: bool,
}

impl<T> Default for Own<T> {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            alone: false,
        }
    }
}

impl<T: Copy> Own<T> {
    /// What the file says. The first line for the same keys counts.
    pub fn look(&self, typed: &[Key]) -> Option<Look<T>> {
        if let Some((_, to)) = self.keys.iter().find(|(keys, _)| keys == typed) {
            return Some(to.map_or(Look::None, Look::Found));
        }
        let open = self.keys.iter().any(|(keys, _)| keys.starts_with(typed));
        open.then_some(Look::Open)
    }
}

/// A key in the form that the tables have.
pub fn plain(key: Key) -> Vec<Key> {
    match key {
        Key::Byte(b'\r' | b'\n') => vec![Key::Enter],
        Key::Byte(0x7f) => vec![Key::Backspace],
        Key::Byte(27) => vec![Key::Escape],
        Key::Modified(inner, 2) => vec![Key::Escape, *inner],
        key => vec![key],
    }
}

/// What the keys before the last one are.
pub fn prefix(typed: &[Key], vi: bool) -> Option<Prefix> {
    match typed {
        [] => Some(Prefix::None),
        [Key::Escape] => Some(Prefix::Meta),
        [Key::Byte(24)] => Some(Prefix::Control),
        [Key::Byte(b':')] if vi => Some(Prefix::Colon),
        [Key::Byte(b'Z')] if vi => Some(Prefix::Zed),
        _ => None,
    }
}

/// The command for these keys in a window.
pub fn look(own: &Own<Command>, typed: &[Key], vi: bool) -> Look<Command> {
    if let Some(found) = own.look(typed) {
        return found;
    }
    let Some((last, before)) = typed.split_last().filter(|_| !own.alone) else {
        return Look::None;
    };
    if prefix(typed, vi).is_some_and(|p| p != Prefix::None) {
        return Look::Open;
    }
    let found = prefix(before, vi).and_then(|before| command(before, last, vi));
    found.map_or(Look::None, Look::Found)
}

/// What these keys do in an answer.
pub fn edit(own: &Own<Edit>, typed: &[Key]) -> Look<Edit> {
    if let Some(found) = own.look(typed) {
        return found;
    }
    if own.alone {
        return Look::None;
    }
    let found = match typed {
        [Key::Escape | Key::Byte(24)] => return Look::Open,
        [Key::Enter] => Edit::Accept,
        [Key::Byte(7)] | [Key::Escape, Key::Escape | Key::Byte(7)] => Edit::Abort,
        [Key::Byte(b'\t')] => Edit::Complete,
        [Key::Left | Key::Byte(2)] => Edit::Back,
        [Key::Right | Key::Byte(6)] => Edit::Forward,
        [Key::Home | Key::Byte(1)] => Edit::Start,
        [Key::End | Key::Byte(5)] => Edit::End,
        [Key::Byte(4) | Key::Delete] => Edit::Delete,
        [Key::Backspace | Key::Byte(8)] => Edit::Rubout,
        [Key::Byte(11)] => Edit::Kill,
        [Key::Byte(21)] | [Key::Byte(24), Key::Backspace] => Edit::KillBack,
        [Key::Byte(17 | 22)] => Edit::Quote,
        [Key::Byte(20)] => Edit::Swap,
        [Key::Byte(25)] => Edit::Yank,
        [Key::Escape, Key::Byte(b'y')] => Edit::YankPop,
        [Key::Escape, Key::Byte(b'\t')] => Edit::Tab,
        [Key::Escape, Key::Byte(b'?')] => Edit::List,
        [Key::Escape, Key::Byte(22) | Key::PageDown] => Edit::Scroll,
        [Key::Escape, Key::Byte(b'b') | Key::Left] => Edit::BackWord,
        [Key::Escape, Key::Byte(b'f') | Key::Right] => Edit::ForwardWord,
        [Key::Escape, Key::Byte(b'd') | Key::Delete] => Edit::KillWord,
        [Key::Escape, Key::Backspace | Key::Byte(8)] => Edit::KillBackWord,
        _ => return Look::None,
    };
    Look::Found(found)
}

/// The first keys that lead to a command.
pub fn way(own: &Own<Command>, command: Command, vi: bool) -> Option<Vec<Key>> {
    let named = [
        Key::Down,
        Key::Up,
        Key::PageDown,
        Key::PageUp,
        Key::Right,
        Key::Left,
        Key::Home,
        Key::End,
    ];
    let bytes = (b' '..=b'~')
        .map(Key::Byte)
        .chain([Key::Byte(b'\t'), Key::Enter, Key::Backspace]);
    let controls = (1..27).filter(|b| !b"\t\r\n".contains(b)).map(Key::Byte);
    let single: Vec<Key> = named.into_iter().chain(bytes).chain(controls).collect();
    let after = |first: Key| {
        single
            .iter()
            .map(move |key| vec![first.clone(), key.clone()])
    };
    let own_keys = own.keys.iter().map(|(keys, _)| keys.clone());
    let mut all = own_keys
        .chain(single.iter().map(|key| vec![key.clone()]))
        .chain(after(Key::Escape))
        .chain(after(Key::Byte(24)))
        .chain(after(Key::Byte(b':')));
    all.find(|keys| look(own, keys, vi) == Look::Found(command))
}

/// The keys as the messages write them: "C-x 2", "M-x", or "Down".
pub fn spelled(typed: &[Key]) -> String {
    let mut out = String::new();
    for (i, key) in typed.iter().enumerate() {
        let is_last = i + 1 == typed.len();
        if *key == Key::Escape && !is_last {
            out += "M-";
            continue;
        }
        out += &match key {
            Key::Byte(b' ') => "SPC".into(),
            Key::Byte(b'\t') => "TAB".into(),
            Key::Byte(b @ 0..=0x1f) => format!("C-{}", (b ^ 0x40).to_ascii_lowercase() as char),
            Key::Byte(b) if b.is_ascii() => (*b as char).to_string(),
            Key::Enter => "RET".into(),
            Key::Escape => "ESC".into(),
            Key::Backspace => "DEL".into(),
            Key::Delete => "Delete".into(),
            Key::Up => "Up".into(),
            Key::Down => "Down".into(),
            Key::Left => "Left".into(),
            Key::Right => "Right".into(),
            Key::Home => "Home".into(),
            Key::End => "End".into(),
            Key::PageUp => "PgUp".into(),
            Key::PageDown => "PgDn".into(),
            _ => "that key".into(),
        };
        if !is_last {
            out.push(' ');
        }
    }
    out
}

pub fn unknown(count: &str, typed: &[Key]) -> String {
    format!("Unknown command ({count}{})", spelled(typed))
}
