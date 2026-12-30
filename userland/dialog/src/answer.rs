//! What dialog writes for the script that called it. Which words, in which order, with what
//! between them, and in which quotes is decided here alone, for all boxes and all options.
use crate::{
    options::{Code, Common, Flag, Kind, Print, Wanted},
    text::{Line, Text},
    view::End,
};
use bu_boxes::{Area, Key};
use std::{
    fs::File,
    io::{self, IsTerminal, Write},
};

/// What a box has for the script when it ends.
#[derive(Default)]
pub struct Said {
    /// The words that are chosen, the text, or the lines.
    pub words: Vec<Vec<u8>>,
    /// The item that Help is about, and its own help.
    pub item: Option<(Vec<u8>, Vec<u8>)>,
    /// The new text of the item.
    pub renamed: Option<Vec<u8>>,
    /// Whether there is a password in it.
    pub is_secret: bool,
}

impl Said {
    pub fn text(text: Vec<u8>) -> Self {
        Self {
            words: vec![text],
            ..Self::default()
        }
    }
}

pub struct Answer {
    pub text: Vec<u8>,
    /// What stands between the answers of two boxes.
    separator: Vec<u8>,
    /// The boxes so far that can have an answer.
    boxes: usize,
}

/// A word for a shell, in quotes if it needs them. Scripts are written for just these: `'` alone
/// brings no double quotes, and in single quotes some characters have a backslash.
fn quoted(word: &[u8], single: bool) -> Vec<u8> {
    const SPECIAL: &[u8] = b" \t\n\\\"`$|&;<>()*?[]{}#~^";
    let needs = |b: &u8| match single {
        true => *b != b'"' && SPECIAL.contains(b) || *b == b'\'',
        false => SPECIAL.contains(b),
    };
    if !word.is_empty() && !word.iter().any(needs) {
        return word.to_vec();
    }
    let quote = if single { b'\'' } else { b'"' };
    let mut new = vec![quote];
    for byte in word {
        let escaped = match single {
            true => matches!(byte, b'\'' | b'\\' | b'\n'),
            false => SPECIAL.contains(byte) && !matches!(byte, b' ' | b'\t'),
        };
        if escaped {
            new.push(b'\\');
        }
        new.push(*byte);
    }
    new.push(quote);
    new
}

/// How one box writes.
struct Writer<'a> {
    kind: Kind,
    common: &'a Common,
    /// Whether `--separate-output` counts here.
    is_separate: bool,
    /// What stands between two words. One from the command line stands before the first word too.
    separator: &'a [u8],
}

impl<'a> Writer<'a> {
    fn new(kind: Kind, common: &'a Common) -> Self {
        let is_separate = common.is(Flag::SeparateOutput)
            && matches!(kind, Kind::Checklist | Kind::BuildList | Kind::TreeView);
        let has_lines = is_separate
            || matches!(
                kind,
                Kind::Form
                    | Kind::PasswordForm
                    | Kind::MixedForm
                    | Kind::Edit
                    | Kind::Calendar
                    | Kind::Time
            );
        let usual: &[u8] = if has_lines { b"\n" } else { b" " };
        Self {
            kind,
            common,
            is_separate,
            separator: common.separator.as_deref().unwrap_or(usual),
        }
    }

    fn is_list(&self) -> bool {
        matches!(
            self.kind,
            Kind::Checklist | Kind::Radiolist | Kind::BuildList | Kind::TreeView
        )
    }

    fn is_form(&self) -> bool {
        matches!(self.kind, Kind::Form | Kind::PasswordForm | Kind::MixedForm)
    }

    /// Whether a separator stands behind each word, also the last one, and not between them.
    fn ends_words(&self) -> bool {
        self.is_form()
            || self.kind == Kind::Edit
            || self.kind == Kind::Checklist && self.is_separate
    }

    fn word(&self, word: &[u8], has_quotes: bool) -> Vec<u8> {
        match has_quotes || self.common.is(Flag::Quoted) {
            true => quoted(word, self.common.is(Flag::SingleQuoted)),
            false => word.to_vec(),
        }
    }

    /// The separator before a part, if something stands before it.
    fn go_on(&self, text: &mut Vec<u8>) {
        if !text.is_empty() || self.common.separator.is_some() {
            text.extend(self.separator);
        }
    }

    fn words(&self, text: &mut Vec<u8>, words: &[Vec<u8>]) {
        // What can be several words has quotes without being asked.
        let has_quotes =
            matches!(self.kind, Kind::Checklist | Kind::BuildList) && !self.is_separate;
        for word in words {
            let word = self.word(word, has_quotes);
            if self.ends_words() {
                text.extend([&word, self.separator].concat());
            } else {
                self.go_on(text);
                text.extend(word);
            }
        }
    }

    /// `HELP`, and the item that it is asked for.
    fn help(&self, said: &Said, has_status: bool) -> Option<Vec<u8>> {
        let (tag, help) = said.item.as_ref()?;
        let is_text = self.common.is(Flag::ItemHelp) && !self.common.is(Flag::HelpTags);
        let has_quotes = has_status && self.is_list() && !self.is_separate;
        let word = self.word(if is_text { help } else { tag }, has_quotes);
        Some([b"HELP ", &word[..]].concat())
    }

    /// What the box says when it ends by this button, if it says anything.
    fn answer(&self, said: &Said, code: Code) -> Option<Vec<u8>> {
        let is_help = code == Code::Help;
        match self.kind {
            _ if code == Code::Cancel => None,
            // A text is one only with OK, and a password is told by nothing else.
            Kind::Edit | Kind::Password if code != Code::Ok => None,
            Kind::Edit => {
                let lines = said.words.iter();
                let ended = lines.flat_map(|line| [line, self.separator].concat());
                Some(ended.collect())
            }
            Kind::Menu | Kind::InputMenu if is_help => self.help(said, false),
            Kind::Menu | Kind::InputMenu => {
                let tag = self.word(&said.item.as_ref()?.0, false);
                Some(match &said.renamed {
                    Some(item) => {
                        [b"RENAMED ", &tag[..], b" ", &self.word(item, false)[..]].concat()
                    }
                    None => tag,
                })
            }
            _ if self.is_list() || self.is_form() => {
                let mut text = Vec::new();
                if is_help {
                    let has_status = self.common.is(Flag::HelpStatus);
                    text = self.help(said, has_status)?;
                    if !has_status {
                        return Some(text);
                    }
                    if self.ends_words() || self.kind == Kind::TreeView && self.is_separate {
                        text.extend(self.separator);
                    }
                }
                self.words(&mut text, &said.words);
                Some(text)
            }
            _ => Some(said.words.concat()),
        }
    }

    /// Whether `--last-key` has a number then. That of a password would be a part of it.
    fn tells_key(&self, said: Option<&Said>, code: Code) -> bool {
        let is_known = match code {
            Code::Ok => true,
            Code::Extra => self.kind != Kind::Edit,
            Code::Help if self.is_list() || self.is_form() => self.common.is(Flag::HelpStatus),
            Code::Help => self.kind != Kind::Edit,
            Code::Cancel => false,
        };
        self.common.is(Flag::LastKey) && is_known && !said.is_some_and(|said| said.is_secret)
    }
}

/// Where the answers go. Each is written when its box is over, so that nothing that happens to a
/// later box takes it back. On a terminal they wait until the boxes are gone.
pub struct Place {
    file: File,
    waits: bool,
    pub has_text: bool,
}

impl Place {
    pub fn new(file: File) -> Self {
        Self {
            waits: file.is_terminal(),
            file,
            has_text: false,
        }
    }

    pub fn take(&mut self, answer: &mut Answer, is_last: bool) -> io::Result<()> {
        if self.waits && !is_last {
            return Ok(());
        }
        let text = std::mem::take(&mut answer.text);
        self.has_text |= !text.is_empty();
        self.file.write_all(&text)
    }
}

impl Answer {
    pub fn new(separator: Vec<u8>) -> Self {
        Self {
            text: Vec::new(),
            separator,
            boxes: 0,
        }
    }

    pub fn size(&mut self, area: Area) {
        self.text
            .extend(format!("Size: {}, {}\n", area.rows, area.columns).bytes());
    }

    /// Take what a box says, or None from one that only shows something, and its last key.
    pub fn give(&mut self, wanted: &Wanted, end: End, said: Option<&Said>, key: Option<&Key>) {
        let writer = Writer::new(wanted.kind, &wanted.common);
        let is_first = self.boxes == 0;
        self.boxes += usize::from(said.is_some());
        // Escape, a signal, and the deadline leave no answer.
        let End::Button(code) = end else {
            return;
        };
        let text = said.and_then(|said| writer.answer(said, code));
        if let Some(text) = &text {
            if !is_first && !writer.is_separate {
                self.text.extend(&self.separator);
            }
            self.text.extend(text);
        }
        let key = key.filter(|_| writer.tells_key(said, code));
        let Some(number) = key.and_then(number_of) else {
            return;
        };
        if let Some(mut text) = text.filter(|_| !writer.ends_words()) {
            let before = text.len();
            writer.go_on(&mut text);
            self.text.extend(&text[before..]);
        }
        self.text.extend(number.to_string().bytes());
        let is_last = matches!(wanted.kind, Kind::Checklist | Kind::Radiolist);
        if !is_last || writer.is_separate {
            self.text.extend(writer.separator);
        }
    }
}

/// The number that a key has for `--last-key`.
fn number_of(key: &Key) -> Option<u16> {
    Some(match key {
        Key::Byte(byte) => u16::from(*byte),
        Key::Enter => 10,
        Key::Escape => 27,
        Key::Down => 258,
        Key::Up => 259,
        Key::Left => 260,
        Key::Right => 261,
        Key::Home => 262,
        Key::Backspace => 263,
        Key::Function(n) => 264 + u16::from(*n),
        Key::Delete => 330,
        Key::Insert => 331,
        Key::PageDown => 338,
        Key::PageUp => 339,
        Key::End => 360,
        Key::Modified(tab, 1) if **tab == Key::Byte(b'\t') => 353,
        _ => return None,
    })
}

/// What `--print-...` writes, on a screen of so many rows and columns.
pub fn print(print: &Print, (rows, columns): (usize, usize)) -> Vec<u8> {
    match print {
        Print::MaxSize => format!("MaxSize: {rows}, {columns}\n").into_bytes(),
        Print::Version => format!("Version: {}\n", env!("CARGO_PKG_VERSION")).into_bytes(),
        Print::Text(text, _, width, only_size, common) => {
            let text = Text::new(text, common);
            let columns = columns.saturating_sub(4).max(1);
            let (all, word) = text.measure();
            let width = match usize::try_from(*width) {
                Ok(0) => (all * common.aspect).isqrt().max(10).max(word),
                Ok(width) => width,
                Err(_) => columns,
            };
            let lines = text.wrap(width.min(columns));
            if *only_size {
                let widest = lines.iter().map(Line::width).max().unwrap_or(0);
                return format!("{} {widest}\n", lines.len()).into_bytes();
            }
            let lines = lines.iter().map(|line| [line.text(), "\n"].concat());
            lines.collect::<String>().into_bytes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn words_are_quoted_when_a_shell_needs_it() {
        for (word, double, single) in [
            ("a", "a", "a"),
            ("", "\"\"", "''"),
            ("a\"b", "\"a\\\"b\"", "a\"b"),
            ("c'd", "c'd", "'c\\'d'"),
            ("$x", "\"\\$x\"", "'$x'"),
            ("\\y", "\"\\\\y\"", "'\\\\y'"),
            ("e f", "\"e f\"", "'e f'"),
            ("g\nh", "\"g\\\nh\"", "'g\\\nh'"),
        ] {
            assert_eq!(quoted(word.as_bytes(), false), double.as_bytes());
            assert_eq!(quoted(word.as_bytes(), true), single.as_bytes());
        }
    }

    fn wanted(kind: Kind, flags: &[Flag]) -> Wanted {
        let mut common = Common::new(&Config::default());
        flags.iter().for_each(|&flag| common.set(flag, true));
        Wanted {
            kind,
            common,
            arguments: Vec::new(),
            group: 0,
            fixed: 0,
            go_on: false,
        }
    }

    /// The words that a shell makes of a text.
    fn read_by_a_shell(text: &[u8]) -> Vec<Vec<u8>> {
        use std::os::unix::ffi::OsStrExt;
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", "eval \"set -- $1\"; printf '%s\\0' \"$@\"", "sh"])
            .arg(std::ffi::OsStr::from_bytes(text))
            .output()
            .expect("a shell");
        assert!(output.status.success(), "{}", text.escape_ascii());
        let words = output.stdout.strip_suffix(b"\0").expect("words");
        words.split(|b| *b == 0).map(<[u8]>::to_vec).collect()
    }

    #[test]
    fn a_shell_gets_the_words_back() {
        // Double quotes keep a backslash that nothing needs, single ones keep each, neither
        // keeps a line feed, and a quote of the other kind alone brings no quotes.
        let letters = |own: &str| -> Vec<char> {
            let plain = "abcXYZ019 \t%=+,.:/-_@!\u{e9}\u{65e5}";
            plain.chars().chain(own.chars()).collect()
        };
        let double = letters("\"`$\\");
        let single = letters("`$|&;<>()*?[]{}#~^");
        let mut seed = 1315_u64;
        let mut next = |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % most
        };
        for (letters, more) in [(double, None), (single, Some(Flag::SingleQuoted))] {
            for kind in [Kind::Checklist, Kind::BuildList, Kind::TreeView] {
                let mut flags = Vec::from_iter(more);
                flags.extend((kind == Kind::TreeView).then_some(Flag::Quoted));
                let wanted = wanted(kind, &flags);
                for _ in 0..20 {
                    let mut word = |_| -> Vec<u8> {
                        let count = next(8);
                        let word = (0..count).map(|_| letters[next(letters.len())]);
                        word.collect::<String>().into_bytes()
                    };
                    let mut words: Vec<_> = (0..20).map(&mut word).collect();
                    if more.is_none() {
                        words.push(b"it's here".to_vec());
                    }
                    let said = Said {
                        words,
                        ..Said::default()
                    };
                    let mut answer = Answer::new(b"\t".to_vec());
                    answer.give(&wanted, End::Button(Code::Ok), Some(&said), None);
                    assert_eq!(read_by_a_shell(&answer.text), said.words);
                }
            }
        }
    }

    #[test]
    fn a_password_is_told_only_with_ok() {
        let secret = || Said {
            is_secret: true,
            ..Said::text(b"secret".to_vec())
        };
        let wanted = wanted(Kind::Password, &[Flag::LastKey, Flag::HelpStatus]);
        let button = End::Button;
        for (end, text) in [
            (button(Code::Ok), &b"secret"[..]),
            (button(Code::Extra), b""),
            (button(Code::Help), b""),
            (button(Code::Cancel), b""),
            (End::Escape, b""),
            (End::Timeout, b""),
            (End::Gone(None), b""),
        ] {
            let mut answer = Answer::new(b"\t".to_vec());
            answer.give(&wanted, end, Some(&secret()), Some(&Key::Byte(b'Q')));
            assert_eq!(answer.text, text, "{end:?}");
        }
    }
}
