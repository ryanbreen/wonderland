//! The keys that a nanorc file binds and unbinds, over the default ones. The names of keys,
//! functions, and menus are those of nanorc(5). Which function each menu has, and the keys that
//! give it, are from the pinned nano 8.4, run as a black box.
use super::*;

/// A menu, as one bit; a table entry can name several.
pub(super) type Menus = u16;
pub(super) const MAIN: Menus = 1;
pub(super) const SEARCH: Menus = 1 << 1;
pub(super) const REPLACE: Menus = 1 << 2;
pub(super) const WITH: Menus = 1 << 3;
pub(super) const YESNO: Menus = 1 << 4;
pub(super) const GOTO: Menus = 1 << 5;
pub(super) const WRITE: Menus = 1 << 6;
pub(super) const INSERT: Menus = 1 << 7;
pub(super) const BROWSER: Menus = 1 << 8;
pub(super) const FIND_FILE: Menus = 1 << 9;
pub(super) const GOTO_DIR: Menus = 1 << 10;
pub(super) const EXECUTE: Menus = 1 << 11;
pub(super) const HELP: Menus = 1 << 12;
const SPELL: Menus = 1 << 13;
const LINTER: Menus = 1 << 14;
const ALL: Menus = (1 << 15) - 1;
const MENUS: [(&str, Menus); 16] = [
    ("all", ALL),
    ("main", MAIN),
    ("help", HELP),
    ("search", SEARCH),
    ("replace", REPLACE),
    ("replacewith", WITH),
    ("yesno", YESNO),
    ("gotoline", GOTO),
    ("writeout", WRITE),
    ("insert", INSERT),
    ("browser", BROWSER),
    ("whereisfile", FIND_FILE),
    ("gotodir", GOTO_DIR),
    ("execute", EXECUTE),
    ("spell", SPELL),
    ("linter", LINTER),
];
/// The menus where text is typed on the status line.
const PROMPTS: Menus = ALL & !(MAIN | YESNO | BROWSER | HELP);
/// The menus that show a text: they move through it alike.
const PAGES: Menus = MAIN | HELP | BROWSER;
const HISTORY: Menus = SEARCH | REPLACE | WITH | FIND_FILE | EXECUTE;

/// A function in some menus, and the default keys that give it there, the first one shown first.
/// A function can be in the list several times, for other menus.
pub(super) struct Function {
    pub name: &'static str,
    menus: Menus,
    keys: &'static str,
}
const fn row(name: &'static str, menus: Menus, keys: &'static str) -> Function {
    Function { name, menus, keys }
}
const FUNCTIONS: &[Function] = &[
    row("help", ALL & !(HELP | YESNO), "^G F1"),
    row("cancel", ALL & !(MAIN | HELP | BROWSER), "^C"),
    row("exit", MAIN, "^X F2"),
    row("exit", HELP, "^X ^C F2"),
    row("exit", BROWSER, "^X ^C F2 ^T"),
    row("writeout", MAIN, "^O F3"),
    row("savefile", MAIN, "^S"),
    row("insert", MAIN, "^R Ins F5"),
    row("whereis", PAGES, "^F ^W F6"),
    row("wherewas", PAGES, "^B ^Q"),
    row("findprevious", PAGES, "M-B M-Q"),
    row("findnext", PAGES, "M-F M-W"),
    row("replace", MAIN, "^\\ M-R"),
    row("cut", MAIN | BROWSER | PROMPTS, "^K F9"),
    row("copy", MAIN, "M-6 M-^"),
    row("paste", MAIN | BROWSER | PROMPTS, "^U F10"),
    row("zap", MAIN, "M-Del"),
    row("chopwordleft", MAIN, "M-Bsp Sh-^Del"),
    row("chopwordright", MAIN, "^Del"),
    row("cutrestoffile", MAIN, "M-T"),
    row("cutrestoffile", EXECUTE, "^V"),
    row("mark", MAIN, "M-A ^6"),
    row("location", MAIN, "^C F11"),
    row("wordcount", MAIN, "M-D"),
    row("execute", MAIN, "^T"),
    row("speller", MAIN, "F12"),
    row("speller", EXECUTE, "^S ^T"),
    row("formatter", MAIN, ""),
    row("formatter", EXECUTE, "^O"),
    row("linter", MAIN, ""),
    row("linter", EXECUTE, "^Y"),
    row("justify", MAIN, "^J F4"),
    row("fulljustify", MAIN, "M-J"),
    row("fulljustify", EXECUTE, "^J"),
    row("indent", MAIN, "M-}"),
    row("unindent", MAIN, "M-{ Sh-Tab"),
    row("comment", MAIN, "M-3"),
    row("complete", MAIN, "^]"),
    row("left", MAIN | BROWSER, "◂"),
    row("right", MAIN | BROWSER, "▸"),
    row("left", PROMPTS, "◂ ^B"),
    row("right", PROMPTS, "▸ ^F"),
    row("up", PAGES, "^P ▴"),
    row("down", PAGES, "^N ▾"),
    row("scrollup", MAIN, "M-▴ M-- M-_"),
    row("scrolldown", MAIN, "M-▾ M-+ M-="),
    row("center", MAIN, ""),
    row("cycle", MAIN, "^L"),
    row("prevword", MAIN | BROWSER | PROMPTS, "^◂ M-Space"),
    row("nextword", MAIN | BROWSER | PROMPTS, "^▸ ^Space"),
    row("home", MAIN | PROMPTS, "^A Home"),
    row("end", MAIN | PROMPTS, "^E End"),
    row("home", BROWSER, "^A"),
    row("end", BROWSER, "^E"),
    row("beginpara", MAIN, "M-( M-9"),
    row("endpara", MAIN, "M-) M-0"),
    row("beginpara", GOTO, "^W"),
    row("endpara", GOTO, "^O"),
    row("prevblock", MAIN | BROWSER, "^▴ M-7"),
    row("nextblock", MAIN | BROWSER, "^▾ M-8"),
    row("toprow", MAIN, "M-Home"),
    row("bottomrow", MAIN, "M-End"),
    row("pageup", PAGES | LINTER, "^Y PgUp F7"),
    row("pagedown", PAGES | LINTER, "^V PgDn F8"),
    row("firstline", MAIN | HELP, "M-\\ ^Home"),
    row("lastline", MAIN | HELP, "M-/ ^End"),
    row("firstline", GOTO, "^Y"),
    row("lastline", GOTO, "^V"),
    row("gotoline", MAIN, "^/ M-G"),
    row("findbracket", MAIN, "M-]"),
    row("anchor", MAIN, "M-Ins M-\""),
    row("prevanchor", MAIN, "M-PgUp"),
    row("nextanchor", MAIN, "M-PgDn M-'"),
    row("prevbuf", MAIN, "M-◂ M-,"),
    row("nextbuf", MAIN, "M-▸ M-."),
    row("verbatim", MAIN | BROWSER | PROMPTS, "M-V"),
    row("tab", MAIN | BROWSER | PROMPTS, "^I"),
    row("enter", MAIN | BROWSER | PROMPTS, "^M Enter"),
    row("delete", MAIN | BROWSER | PROMPTS, "^D Del"),
    row("backspace", MAIN | BROWSER | PROMPTS, "^H Bsp"),
    row("recordmacro", MAIN, "M-:"),
    row("runmacro", MAIN, "M-;"),
    row("undo", MAIN, "M-U"),
    row("redo", MAIN, "M-E"),
    row("refresh", ALL, "^L"),
    row("suspend", MAIN, ""),
    row("suspend", EXECUTE, "^Z"),
    row("casesens", SEARCH | REPLACE, "M-C"),
    row("regexp", SEARCH | REPLACE, "M-R"),
    row("backwards", SEARCH | REPLACE, "M-B"),
    row("older", HISTORY, "^P ▴"),
    row("newer", HISTORY, "^N ▾"),
    row("flipreplace", SEARCH | REPLACE, "^R"),
    row("flipgoto", SEARCH | GOTO, "^T ^/"),
    row("flipexecute", INSERT, "^X"),
    row("flippipe", EXECUTE, "M-\\"),
    row("flipnewbuffer", INSERT | EXECUTE, "M-F"),
    row("flipconvert", INSERT, "M-N"),
    row("dosformat", WRITE, "M-D"),
    row("macformat", WRITE, "M-M"),
    row("append", WRITE, "M-A"),
    row("prepend", WRITE, "M-P"),
    row("backup", WRITE, "M-B"),
    row("discardbuffer", WRITE, ""),
    row("browser", WRITE | INSERT, "^T"),
    row("gotodir", BROWSER, "^/ M-G"),
    row("firstfile", BROWSER, "M-\\ Home"),
    row("lastfile", BROWSER, "M-/ End"),
    row("firstfile", FIND_FILE, "^Y M-\\"),
    row("lastfile", FIND_FILE, "^V M-/"),
    row("nohelp", ALL & !HELP, "M-X"),
    row("zero", MAIN, "M-Z"),
    row("constantshow", MAIN, "M-C"),
    row("softwrap", MAIN, "M-S"),
    row("linenumbers", MAIN, "M-N"),
    row("whitespacedisplay", MAIN, "M-P"),
    row("nosyntax", MAIN, "M-Y"),
    row("smarthome", MAIN, "M-H"),
    row("autoindent", MAIN, "M-I"),
    row("cutfromcursor", MAIN, "M-K"),
    row("breaklonglines", MAIN, "M-L"),
    row("tabstospaces", MAIN, "M-O"),
    row("mouse", MAIN, "M-M"),
];
/// The keys under -/, where they differ from the table.
const MODERN: &[(&str, Menus, &str)] = &[
    ("help", ALL, "^H F1"),
    ("exit", MAIN, "^Q F2"),
    ("exit", HELP, "^H ^Q"),
    ("writeout", MAIN, "^W F3"),
    ("insert", MAIN, "^O Ins"),
    ("whereis", MAIN, "^F F6"),
    ("wherewas", MAIN, "^B"),
    ("findprevious", MAIN | HELP, "^D M-B"),
    ("findnext", MAIN | HELP, "^G M-F"),
    ("replace", MAIN, "^R ^\\"),
    ("cut", MAIN, "^X ^K"),
    ("copy", MAIN, "^C M-6"),
    ("paste", MAIN, "^V ^U"),
    ("execute", MAIN, "^E"),
    ("speller", EXECUTE, "^T ^S"),
    ("location", MAIN, "^P F11"),
    ("gotoline", MAIN, "^T ^/"),
    ("undo", MAIN, "^Z M-U"),
    ("redo", MAIN, "^Y M-E"),
    ("mark", MAIN, "^A M-A"),
    ("home", MAIN, "Home"),
    ("end", MAIN, "End"),
    ("up", MAIN | HELP, "▴"),
    ("down", MAIN | HELP, "▾"),
    ("pageup", MAIN | HELP, "PgUp F7"),
    ("pagedown", MAIN | HELP, "PgDn F8"),
    ("backspace", MAIN, "Bsp"),
    ("delete", MAIN, "Del"),
];
impl Function {
    fn keys(&self, menu: Menus, modern: bool) -> impl Iterator<Item = &'static str> {
        let own = MODERN
            .iter()
            .find(|m| modern && m.0 == self.name && m.1 & menu != 0);
        own.map_or(self.keys, |m| m.2).split_whitespace()
    }
    /// The first default key without -/, as the terminal sends it.
    pub fn typed(&self) -> Vec<Key> {
        self.keys.split(' ').next().map_or(vec![], keys_of)
    }
}
pub(super) fn known(name: &[u8]) -> bool {
    FUNCTIONS.iter().any(|f| f.name.as_bytes() == name)
}
pub(super) fn function(name: &[u8], menu: Menus) -> Option<&'static Function> {
    FUNCTIONS
        .iter()
        .find(|f| f.name.as_bytes() == name && f.menus & menu != 0)
}

/// A key that can be bound.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Code {
    Control(u8),
    Meta(u8),
    /// Meta with a capital letter, once a file binds one of them.
    ShiftMeta(u8),
    Function(u8),
    Insert,
    Delete,
}
impl Code {
    /// The code of a key that was typed, after Escape when `meta`.
    pub fn of(key: &Key, meta: bool, shifted: bool) -> Option<Self> {
        Some(match key {
            Key::Byte(c @ 32..=126) if meta => {
                if shifted && c.is_ascii_uppercase() {
                    Self::ShiftMeta(c.to_ascii_lowercase())
                } else {
                    Self::Meta(c.to_ascii_lowercase())
                }
            }
            _ if meta => return None,
            Key::Byte(c @ 0..=31) => Self::Control(*c),
            Key::Enter => Self::Control(13),
            Key::Function(n) => Self::Function(*n),
            Key::Insert => Self::Insert,
            Key::Delete => Self::Delete,
            Key::Modified(base, bits) => match (&**base, bits) {
                (Key::Function(n), 1) => Self::Function(n + 12),
                (Key::Byte(b'h'), 4) => Self::Control(8),
                _ => return None,
            },
            _ => return None,
        })
    }
    /// The message for a key that does nothing.
    pub fn unbound(self) -> String {
        let name = match self {
            Self::Control(c) => format!(": ^{}", (c ^ 64) as char),
            Self::Meta(c) => format!(": M-{}", (c as char).to_ascii_uppercase()),
            Self::ShiftMeta(c) => format!(": Sh-M-{}", (c as char).to_ascii_uppercase()),
            Self::Function(n) => format!(": F{n}"),
            Self::Insert | Self::Delete => String::new(),
        };
        format!("Unbound key{name}")
    }
}
/// The key that a name in a nanorc file stands for, and the name as the help lines show it.
fn parse(name: &str) -> Option<(Code, String)> {
    let upper = name.to_ascii_uppercase();
    let one = |s: &str| match s.as_bytes() {
        b"SPACE" => Some(b' '),
        [c @ 33..=126] => Some(*c),
        _ => None,
    };
    let shown = |c: u8| {
        if c == b' ' {
            "Space".to_string()
        } else {
            (c as char).to_string()
        }
    };
    if let Some(rest) = upper.strip_prefix('^') {
        let c = one(rest)?;
        let code = match c {
            b' ' | b'@' | b'`' => 0,
            b'/' | b'-' | b'_' => 31,
            b'A'..=b'Z' | b'\\' | b']' | b'^' => c & 31,
            _ => return None,
        };
        return Some((Code::Control(code), format!("^{}", shown(c))));
    }
    if let Some(rest) = upper.strip_prefix("SH-M-") {
        let c = one(rest).filter(u8::is_ascii_uppercase)?;
        let code = Code::ShiftMeta(c.to_ascii_lowercase());
        return Some((code, format!("Sh-M-{}", shown(c))));
    }
    if let Some(rest) = upper.strip_prefix("M-") {
        let c = one(rest)?;
        return Some((
            Code::Meta(c.to_ascii_lowercase()),
            format!("M-{}", shown(c)),
        ));
    }
    if let Some(rest) = upper.strip_prefix('F') {
        let end = rest.find(|c: char| !c.is_ascii_digit());
        let n = rest[..end.unwrap_or(rest.len())].parse().ok()?;
        return (1..=24)
            .contains(&n)
            .then(|| (Code::Function(n), format!("F{n}")));
    }
    match &upper[..] {
        "INS" => Some((Code::Insert, "Ins".into())),
        "DEL" => Some((Code::Delete, "Del".into())),
        _ => None,
    }
}
/// The keys to type for a name in the help lines.
pub(super) fn keys_of(name: &str) -> Vec<Key> {
    if let Some((code, _)) = parse(name) {
        return match code {
            Code::Control(8) => vec![Key::Modified(Key::Byte(b'h').into(), 4)],
            Code::Control(13) => vec![Key::Enter],
            Code::Control(c) => vec![Key::Byte(c)],
            Code::Meta(c) => vec![Key::Escape, Key::Byte(c)],
            Code::ShiftMeta(c) => vec![Key::Escape, Key::Byte(c.to_ascii_uppercase())],
            Code::Function(n @ 1..=12) => vec![Key::Function(n)],
            Code::Function(n) => vec![Key::Modified(Key::Function(n - 12).into(), 1)],
            Code::Insert => vec![Key::Insert],
            Code::Delete => vec![Key::Delete],
        };
    }
    let (mut bits, mut base) = (0, name);
    for (prefix, bit) in [("M-", 2), ("Sh-", 1), ("^", 4)] {
        if let Some(rest) = base.strip_prefix(prefix) {
            (bits, base) = (bits | bit, rest)
        }
    }
    let key = match base {
        "◂" => Key::Left,
        "▸" => Key::Right,
        "▴" => Key::Up,
        "▾" => Key::Down,
        "Home" => Key::Home,
        "End" => Key::End,
        "PgUp" => Key::PageUp,
        "PgDn" => Key::PageDown,
        "Ins" => Key::Insert,
        "Del" => Key::Delete,
        "Bsp" => Key::Backspace,
        "Enter" => Key::Enter,
        "Tab" => Key::Byte(9),
        _ => return vec![],
    };
    match bits {
        0 => vec![key],
        2 => vec![Key::Escape, key],
        _ => vec![Key::Modified(key.into(), bits)],
    }
}

/// What a key does in place of its default.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(super) enum Bound {
    Nothing,
    Function(&'static str),
    /// Text to type, with the names of functions in braces.
    Text(Vec<u8>),
}
#[derive(Clone)]
struct Bind {
    code: Code,
    name: String,
    menus: Menus,
    bound: Bound,
}
#[derive(Clone, Default)]
pub(super) struct Keymap {
    /// At most one for a key in a menu; later lines are further on.
    binds: Vec<Bind>,
    pub shifted: bool,
}
impl Keymap {
    /// Take the words after bind, or after unbind.
    pub fn change(&mut self, bind: bool, mut rest: &[u8]) -> Result<(), Vec<u8>> {
        let key = options::word(&mut rest);
        if key.is_empty() {
            return Err("Missing key name".into());
        }
        let named = std::str::from_utf8(key).unwrap_or_default();
        if named == "^[" {
            return Err("Keystroke ^[ may not be rebound".into());
        }
        let Some((code, name)) = parse(named) else {
            return Err([b"Key name ", key, b" is invalid"].concat());
        };
        let mut text = None;
        let mut function_name = &b""[..];
        if bind {
            if let Some(body) = rest.strip_prefix(b"\"") {
                let Some(end) = body.iter().rposition(|&c| c == b'"') else {
                    return Err([b"Argument '", rest, b"' has an unterminated \""].concat());
                };
                text = Some(body[..end].to_vec());
                function_name = &rest[..=end];
                rest = body[end + 1..].trim_ascii_start();
            } else {
                function_name = options::word(&mut rest);
                if function_name.is_empty() {
                    return Err("Must specify a function to bind the key to".into());
                }
            }
        }
        let menu = options::word(&mut rest);
        if menu.is_empty() {
            return Err("Must specify a menu (or \"all\") in which to bind/unbind the key".into());
        }
        let Some((_, menus)) = MENUS.iter().find(|m| m.0.as_bytes() == menu) else {
            return Err([b"Unknown menu: ", menu].concat());
        };
        let rows = || {
            FUNCTIONS
                .iter()
                .filter(|f| f.name.as_bytes() == function_name)
        };
        let (bound, own) = match (bind, text) {
            (false, _) => (Bound::Nothing, 0),
            (true, Some(text)) => (Bound::Text(text), menus & !YESNO),
            (true, None) => match rows().next() {
                Some(f) => (
                    Bound::Function(f.name),
                    menus & rows().fold(0, |all, f| all | f.menus),
                ),
                None => return Err([b"Unknown function: ", function_name].concat()),
            },
        };
        if bind && own == 0 {
            let words = [
                b"Function '",
                function_name,
                b"' does not exist in menu '",
                menu,
            ];
            return Err([&words.concat()[..], b"'"].concat());
        }
        for old in self.binds.iter_mut().filter(|b| b.code == code) {
            old.menus &= !menus
        }
        self.binds.retain(|b| b.menus != 0);
        self.shifted |= bind && matches!(code, Code::ShiftMeta(_));
        for (menus, bound) in [(menus & !own, Bound::Nothing), (own, bound)] {
            if menus != 0 {
                self.binds.push(Bind {
                    code,
                    name: name.clone(),
                    menus,
                    bound,
                })
            }
        }
        Ok(())
    }
    pub fn is_empty(&self) -> bool {
        self.binds.is_empty()
    }
    /// Whether a line of the file names this key.
    pub fn names(&self, code: Code) -> bool {
        self.binds.iter().any(|b| b.code == code)
    }
    pub fn find(&self, menu: Menus, code: Code) -> Option<&Bound> {
        let own = self
            .binds
            .iter()
            .find(|b| b.code == code && b.menus & menu != 0);
        own.map(|b| &b.bound)
    }
    /// The key to show for a function of a menu, the last one that was bound first.
    fn shown(&self, menu: Menus, f: &Function, modern: bool) -> Option<String> {
        let own = self
            .binds
            .iter()
            .rev()
            .find(|b| b.menus & menu != 0 && b.bound == Bound::Function(f.name));
        own.map(|b| b.name.clone()).or_else(|| {
            f.keys(menu, modern)
                .find(|k| parse(k).is_none_or(|(code, _)| self.find(menu, code).is_none()))
                .map(str::to_string)
        })
    }
    /// The same for the function that a default key of the help lines gives.
    pub fn now(&self, menu: Menus, default: &str, modern: bool) -> Option<String> {
        match FUNCTIONS
            .iter()
            .find(|f| f.menus & menu != 0 && f.keys(menu, modern).next() == Some(default))
        {
            Some(f) => self.shown(menu, f, modern),
            None => Some(default.into()),
        }
    }
    /// The key of the function that the table does not give one.
    pub fn extra(&self, menu: Menus, name: &str) -> Option<String> {
        self.shown(menu, function(name.as_bytes(), menu)?, false)
    }
    /// What stops nano from starting: a file that leaves no key to go out.
    pub fn locked_in(&self, modern: bool) -> Option<&'static str> {
        let gone = |name: &str, menu| {
            function(name.as_bytes(), menu).is_none_or(|f| self.shown(menu, f, modern).is_none())
        };
        if gone("exit", MAIN) {
            Some("No key is bound to function 'Exit' in menu 'main'.  Exiting.")
        } else if gone("cancel", YESNO) {
            Some("No key is bound to function 'Cancel' in menu 'yesno'.  Exiting.")
        } else {
            None
        }
    }
}
