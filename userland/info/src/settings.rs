//! The variables, and the file of keys and variables (.infokey). Both are as the chapters
//! "Manipulating Variables" and "Customizing Key Bindings and Variables" of the reference's
//! manual tell them.
use crate::keys::{plain, Command, Edit, Own, EDITS, NAMES};
use bu_screen::Key;

/// What a variable can be.
pub enum Kind {
    /// Off or On.
    Switch(bool),
    /// One of these names. The first one is the default.
    Choice(&'static [&'static str]),
    Number(usize),
    /// Names of colors and fonts, with commas between them.
    Style(&'static str),
}

pub const VARIABLES: &[(&str, Kind, &str)] = &[
    (
        "active-link-style",
        Kind::Style("bold"),
        "How the entry or reference looks that RET follows",
    ),
    (
        "automatic-footnotes",
        Kind::Switch(false),
        "Show the footnotes of each node in a window",
    ),
    (
        "automatic-tiling",
        Kind::Switch(false),
        "Give all windows the same number of lines when one opens or closes",
    ),
    (
        "cursor-movement-scrolls",
        Kind::Switch(true),
        "Go on to other nodes when the cursor moves past an end",
    ),
    (
        "errors-ring-bell",
        Kind::Switch(true),
        "Ring the bell when a key cannot do its work",
    ),
    (
        "follow-strategy",
        Kind::Choice(&["remain", "path"]),
        "Look for another manual beside this one first, or only on the path",
    ),
    (
        "gc-compressed-files",
        Kind::Switch(false),
        "Changes nothing here",
    ),
    (
        "hide-note-references",
        Kind::Switch(false),
        "Leave out the names of nodes and the marks around references",
    ),
    (
        "highlight-searches",
        Kind::Switch(true),
        "Mark the matches of the last search",
    ),
    (
        "infopath-no-defaults",
        Kind::Switch(false),
        "Leave the usual directories out, also where INFOPATH has an empty name",
    ),
    (
        "ISO-Latin",
        Kind::Switch(true),
        "Changes nothing here: text is UTF-8",
    ),
    (
        "key-time",
        Kind::Number(100),
        "How many milliseconds the parts of a key can be apart",
    ),
    (
        "link-style",
        Kind::Style("underline"),
        "How entries and references look",
    ),
    (
        "match-style",
        Kind::Style("standout"),
        "How the matches of a search look",
    ),
    (
        "min-search-length",
        Kind::Number(1),
        "How many characters a search needs",
    ),
    (
        "mouse",
        Kind::Choice(&["Off", "normal-tracking"]),
        "Move the window with the wheel of the mouse",
    ),
    (
        "nodeline",
        Kind::Choice(&["pointers", "no", "print"]),
        "Show the pointers in the first line of a node, or nothing, or all of the line",
    ),
    (
        "scroll-behavior",
        Kind::Choice(&["Continuous", "Next Only", "Page Only"]),
        "Where a screen past the end of a node leads",
    ),
    (
        "scroll-behaviour",
        Kind::Choice(&["Continuous", "Next Only", "Page Only"]),
        "Another spelling of scroll-behavior",
    ),
    (
        "scroll-last-node",
        Kind::Choice(&["Stop", "Top"]),
        "What comes after the last node",
    ),
    (
        "scroll-step",
        Kind::Number(1),
        "How many lines the window moves when the cursor leaves it, or 0 to have it in the middle",
    ),
    (
        "search-skip-screen",
        Kind::Switch(false),
        "Go on with a search behind what is on the screen",
    ),
    (
        "show-index-match",
        Kind::Switch(true),
        "Show in the entry what part of it was looked for",
    ),
    (
        "visible-bell",
        Kind::Switch(false),
        "Flash the screen in place of the bell",
    ),
];

/// Colors and fonts, with the codes that ECMA-48 (8.3.117) gives them.
const STYLES: &[(&str, &str)] = &[
    ("black", "30"),
    ("red", "31"),
    ("green", "32"),
    ("yellow", "33"),
    ("blue", "34"),
    ("magenta", "35"),
    ("cyan", "36"),
    ("white", "37"),
    ("nocolour", "39"),
    ("nocolor", "39"),
    ("bgblack", "40"),
    ("bgred", "41"),
    ("bggreen", "42"),
    ("bgyellow", "43"),
    ("bgblue", "44"),
    ("bgmagenta", "45"),
    ("bgcyan", "46"),
    ("bgwhite", "47"),
    ("bgnocolour", "49"),
    ("bgnocolor", "49"),
    ("underline", "4"),
    ("nounderline", "24"),
    ("standout", "7"),
    ("nostandout", "27"),
    ("bold", "1"),
    ("regular", "22"),
    ("nobold", "22"),
    ("blink", "5"),
    ("noblink", "25"),
];

const SWITCH: &[&str] = &["Off", "On"];

pub struct Settings {
    /// For each variable, a number, or the place of its value among the names it can have.
    numbers: Vec<usize>,
    /// The codes and the names of the styles.
    styles: Vec<(String, String)>,
}

impl Default for Settings {
    fn default() -> Self {
        let mut all = Self {
            numbers: vec![0; VARIABLES.len()],
            styles: vec![Default::default(); VARIABLES.len()],
        };
        for (i, (_, kind, _)) in VARIABLES.iter().enumerate() {
            match kind {
                Kind::Switch(on) => all.numbers[i] = usize::from(*on),
                Kind::Choice(_) => {}
                Kind::Number(n) => all.numbers[i] = *n,
                Kind::Style(names) => {
                    all.styles[i] = (codes(names).unwrap_or_default(), (*names).into());
                }
            }
        }
        all
    }
}

/// The codes for a list of styles.
fn codes(names: &str) -> Option<String> {
    let names = names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty());
    let codes: Option<Vec<&str>> = names
        .map(|name| {
            STYLES
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, code)| *code)
        })
        .collect();
    codes.map(|codes| codes.join(";"))
}

/// The place of a variable in the table.
pub fn variable(name: &str) -> Option<usize> {
    let place = VARIABLES.iter().position(|(n, _, _)| *n == name)?;
    // The two spellings are one variable.
    Some(place - usize::from(name == "scroll-behaviour"))
}

/// The names that a variable's value can have.
pub fn values(place: usize) -> Vec<&'static str> {
    match VARIABLES[place].1 {
        Kind::Switch(_) => SWITCH.to_vec(),
        Kind::Choice(names) => names.to_vec(),
        Kind::Number(_) => Vec::new(),
        Kind::Style(_) => {
            let names = STYLES.iter().map(|(name, _)| *name);
            names
                .filter(|n| !n.ends_with("color") && *n != "nobold")
                .collect()
        }
    }
}

impl Settings {
    pub fn number(&self, name: &str) -> usize {
        variable(name).map_or(0, |place| self.numbers[place])
    }

    /// Whether a switch is on.
    pub fn on(&self, name: &str) -> bool {
        self.number(name) != 0
    }

    /// Whether the directories alone say which manual another one names.
    pub fn by_path(&self) -> bool {
        self.number("follow-strategy") == 1
    }

    /// The codes of a style.
    pub fn style(&self, name: &str) -> &str {
        variable(name).map_or("", |place| &self.styles[place].0)
    }

    pub fn value(&self, place: usize) -> String {
        match VARIABLES[place].1 {
            Kind::Style(_) => self.styles[place].1.clone(),
            Kind::Number(_) => self.numbers[place].to_string(),
            _ => values(place)[self.numbers[place]].into(),
        }
    }

    pub fn set(&mut self, name: &str, value: &str) -> Result<(), String> {
        let place = variable(name).ok_or_else(|| format!("{name}: no such variable"))?;
        let bad = || format!("value {value} is not valid for variable {name}");
        match VARIABLES[place].1 {
            Kind::Style(_) => {
                self.styles[place] = (codes(value).ok_or_else(bad)?, value.into());
            }
            Kind::Number(_) => {
                let number = value.parse::<u32>().ok().filter(|&n| n <= i32::MAX as u32);
                self.numbers[place] = number.ok_or_else(bad)? as usize;
            }
            _ => {
                let names = values(place);
                let mut names = names.iter();
                let found = names.position(|name| name.eq_ignore_ascii_case(value));
                self.numbers[place] = found.ok_or_else(bad)?;
            }
        }
        Ok(())
    }

    /// Whether a wrong value for a variable ends the program. The reference goes on when it is not
    /// for a number.
    pub fn is_needed(assignment: &str) -> bool {
        let name = assignment.split('=').next().unwrap_or_default();
        !assignment.contains('=')
            || variable(name).is_none_or(|n| matches!(VARIABLES[n].1, Kind::Number(_)))
    }

    /// NAME=VALUE, as -v and the file have it.
    pub fn assign(&mut self, text: &str) -> Result<(), String> {
        match text.split_once('=') {
            Some((name, value)) => self.set(name, value),
            None => Err(format!("malformed variable assignment: {text}")),
        }
    }
}

/// The keys of a file.
#[derive(Default)]
pub struct Keys {
    pub window: Own<Command>,
    pub answer: Own<Edit>,
}

/// The most mistakes that are told of a file, which can be any file.
const MOST: usize = 20;

/// Read a file of keys and variables. What is wrong comes back, with the number of its line,
/// and all other lines count.
pub fn read(text: &[u8], keys: &mut Keys, settings: &mut Settings) -> Vec<String> {
    #[derive(PartialEq)]
    enum Section {
        Window,
        Answer,
        Variables,
    }
    let mut section = Section::Window;
    let mut wrong = Vec::new();
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        if line.is_empty() || line == b"\r" {
            continue;
        }
        let mut say = |what: String| {
            if wrong.len() < MOST {
                wrong.push(format!("line {}: {what}", i + 1));
            }
        };
        let is = |name: &[u8]| {
            let rest = line.strip_prefix(name);
            rest.is_some_and(|rest| rest.first().is_none_or(u8::is_ascii_whitespace))
        };
        if is(b"#info") {
            section = Section::Window;
        } else if is(b"#echo-area") {
            section = Section::Answer;
        } else if is(b"#var") {
            section = Section::Variables;
        } else if is(b"#stop") {
            match section {
                Section::Window => keys.window.alone = true,
                Section::Answer => keys.answer.alone = true,
                Section::Variables => {}
            }
        } else if line[0] == b'#' {
            // A comment.
        } else if section == Section::Variables {
            let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line));
            let name = line.split('=').next().unwrap_or_default();
            if !line.contains('=') || name.contains([' ', '\t']) {
                say("missing `=' immediately after variable name".into());
            } else if let Err(why) = settings.assign(&line) {
                say(why);
            }
        } else {
            match binding(line) {
                Err(why) => say(why),
                Ok((typed, name, extra)) => {
                    if extra {
                        say(format!("extra characters following action `{name}'"));
                    }
                    let command = NAMES.iter().find(|(n, _, _)| *n == name).map(|n| n.1);
                    let edit = EDITS.iter().find(|(n, _, _)| *n == name).map(|n| n.1);
                    if name != "invalid" && command.is_none() && edit.is_none() {
                        say(format!("unknown action `{name}'"));
                    } else if section == Section::Window {
                        keys.window.keys.push((typed, command));
                    } else {
                        keys.answer.keys.push((typed, edit));
                    }
                }
            }
        }
    }
    wrong
}

/// The keys and the name in a line of the file, and whether more is behind them.
fn binding(line: &[u8]) -> Result<(Vec<Key>, String, bool), String> {
    let mut typed = Vec::new();
    let mut at = 0;
    while let Some(&byte) = line.get(at).filter(|b| !b.is_ascii_whitespace()) {
        at += 1;
        let next = line.get(at).copied();
        let key = match byte {
            b'^' => {
                at += 1;
                match next {
                    Some(b'?') => Key::Backspace,
                    Some(c @ (b'A'..=b'_' | b'a'..=b'z')) => Key::Byte(c & 0x1f),
                    Some(c @ (b' ' | b'@')) => {
                        return Err(format!("NUL character (^{}) not permitted", c as char));
                    }
                    _ => return Err("^ without a letter after it".into()),
                }
            }
            b'\\' => {
                at += 1;
                match next {
                    Some(b'b') => Key::Byte(8),
                    Some(b'e' | b'm') => Key::Escape,
                    Some(b'n' | b'r') => Key::Enter,
                    Some(b't') => Key::Byte(b'\t'),
                    Some(b'k') => {
                        at += 1;
                        match line.get(at - 1) {
                            Some(b'u') => Key::Up,
                            Some(b'd') => Key::Down,
                            Some(b'l') => Key::Left,
                            Some(b'r') => Key::Right,
                            Some(b'U') => Key::PageUp,
                            Some(b'D') => Key::PageDown,
                            Some(b'h') => Key::Home,
                            Some(b'e') => Key::End,
                            Some(b'x') => Key::Delete,
                            _ => return Err("no key has the name after \\k".into()),
                        }
                    }
                    Some(c) => Key::Byte(c),
                    None => return Err("nothing after \\".into()),
                }
            }
            _ => Key::Byte(byte),
        };
        typed.extend(plain(key));
    }
    if typed.is_empty() {
        return Err("missing key sequence".into());
    }
    let mut words = line[at.min(line.len())..]
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let name = words
        .next()
        .filter(|word| word[0] != b'#')
        .ok_or("missing action name")?;
    let name = String::from_utf8_lossy(name).into_owned();
    let extra = words.next().is_some_and(|word| word[0] != b'#');
    Ok((typed, name, extra))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{look, spelled, Look};

    #[test]
    fn any_file_is_read() {
        let parts = [
            "#info\n",
            "#echo-area\n",
            "#var\n",
            "#stop\n",
            "\\",
            "\\k",
            "\\ku",
            "^",
            "^x",
            "x",
            " ",
            "\t",
            "=",
            "\n",
            "quit",
            "next-node",
            "echo-area-abort",
            "mouse",
            "nodeline=no",
            "\0",
            "\u{e9}",
            "invalid",
        ];
        let mut state = 9_u64;
        for _ in 0..3000 {
            let mut text = Vec::new();
            for _ in 0..40 {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                text.extend(parts[(state >> 33) as usize % parts.len()].bytes());
            }
            let (mut keys, mut settings) = (Keys::default(), Settings::default());
            assert!(read(&text, &mut keys, &mut settings).len() <= MOST);
            assert!(keys.window.keys.iter().all(|(typed, _)| !typed.is_empty()));
        }
    }

    #[test]
    fn a_file_sets_keys_and_variables() {
        let text = b"x next-node # comment\n^xq up-node\n\\mz prev-node\nabc top-node\nx quit\nn invalid\n\
            \\kd\\  quit\ny quit z\n  quit\n#echo-area\n^b echo-area-abort\n#var\nscroll-step=3\n\
            link-style=red,bold\nmouse = Off\nkey-time=x\nnodeline=PRINT\n";
        let (mut keys, mut settings) = (Keys::default(), Settings::default());
        let wrong = read(text, &mut keys, &mut settings);
        assert_eq!(
            wrong,
            [
                "line 8: extra characters following action `quit'",
                "line 9: missing key sequence",
                "line 15: missing `=' immediately after variable name",
                "line 16: value x is not valid for variable key-time",
            ]
        );
        assert_eq!(settings.number("scroll-step"), 3);
        assert_eq!(settings.style("link-style"), "31;1");
        assert_eq!(settings.value(variable("nodeline").unwrap()), "print");
        let to = |typed: &[Key]| look(&keys.window, typed, false);
        let byte = Key::Byte;
        assert_eq!(to(&[byte(b'x')]), Look::Found(Command::Next));
        assert_eq!(to(&[byte(24), byte(b'q')]), Look::Found(Command::Up));
        assert_eq!(to(&[byte(24), byte(b'2')]), Look::Found(Command::Split));
        assert_eq!(to(&[Key::Escape, byte(b'z')]), Look::Found(Command::Prev));
        assert_eq!(to(&[byte(b'a'), byte(b'b')]), Look::Open);
        assert_eq!(to(&[byte(b'n')]), Look::None);
        assert_eq!(to(&[Key::Down, byte(b' ')]), Look::Found(Command::Quit));
        assert_eq!(spelled(&keys.window.keys[1].0), "C-x q");
    }
}
