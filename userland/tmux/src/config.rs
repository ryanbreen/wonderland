//! The language of configuration files, of the command prompt, and of commands in options.
use crate::command::{Arg, Command, List};
use std::rc::Rc;

/// What the text can ask for while it is read.
pub trait World {
    fn variable(&self, name: &str) -> Option<String>;
    fn assign(&mut self, name: &str, value: &str, hidden: bool);
    /// Whether a condition holds, which is a format.
    fn holds(&mut self, condition: &str) -> bool;
    fn home(&self, user: &str) -> Option<String>;
    /// What a name stands for in `command-alias`.
    fn alias(&self, name: &str) -> Option<String>;
}

/// One command before its name is looked up.
struct Line {
    number: usize,
    words: Vec<Word>,
}

enum Word {
    Text(String),
    Block(Vec<Vec<Line>>),
    /// Commands that were read before.
    Commands(Rc<List>),
}

struct Reader<'a> {
    text: &'a [u8],
    at: usize,
    number: usize,
    world: &'a mut dyn World,
    /// Whether what is read now counts, for each `%if` around it, and whether one of its parts did.
    conditions: Vec<(bool, bool)>,
}

/// An error with the number of its line.
pub struct Problem(pub usize, pub String);

fn syntax(number: usize) -> Problem {
    Problem(number, "syntax error".to_owned())
}

/// Read commands from a text. `name` is that of its file.
pub fn read(text: &str, name: Option<&Rc<str>>, world: &mut dyn World) -> Result<List, Problem> {
    let mut reader = Reader {
        text: text.as_bytes(),
        at: 0,
        number: 1,
        world,
        conditions: Vec::new(),
    };
    let groups = reader.groups(false)?;
    if !reader.conditions.is_empty() {
        return Err(syntax(reader.number));
    }
    build(groups, name, world)
}

/// Commands from the words of an argument list, where a word that ends in `;` ends a command.
pub fn from_words(words: &[Arg], world: &mut dyn World) -> Result<List, String> {
    let mut lines: Vec<Vec<Word>> = vec![Vec::new()];
    for word in words {
        let word = match word {
            Arg::Text(word) => word,
            Arg::List(list) => {
                if let Some(line) = lines.last_mut() {
                    line.push(Word::Commands(list.clone()));
                }
                continue;
            }
        };
        let (word, ends) = match word.strip_suffix(';') {
            Some(start) => match start.strip_suffix('\\') {
                Some(start) => (format!("{start};"), false),
                None => (start.to_owned(), true),
            },
            None => (word.clone(), false),
        };
        if let Some(line) = lines.last_mut().filter(|_| !ends || !word.is_empty()) {
            line.push(Word::Text(word));
        }
        if ends {
            lines.push(Vec::new());
        }
    }
    let group = lines
        .into_iter()
        .filter(|words| !words.is_empty())
        .map(|words| Line { number: 0, words })
        .collect();
    build(vec![group], None, world).map_err(|Problem(_, message)| message)
}

fn build(
    groups: Vec<Vec<Line>>,
    name: Option<&Rc<str>>,
    world: &mut dyn World,
) -> Result<List, Problem> {
    let mut list = List::default();
    for group in groups {
        let mut commands = Vec::new();
        for line in group {
            command(line, name, world, &mut commands, true)?;
        }
        if !commands.is_empty() {
            list.0.push(commands);
        }
    }
    Ok(list)
}

fn command(
    line: Line,
    name: Option<&Rc<str>>,
    world: &mut dyn World,
    out: &mut Vec<Rc<Command>>,
    aliases: bool,
) -> Result<(), Problem> {
    let Line { number, words } = line;
    let alias = match words.first() {
        Some(Word::Text(first)) if aliases => world.alias(first),
        _ => None,
    };
    if let Some(alias) = alias {
        let mut reader = Reader {
            text: alias.as_bytes(),
            at: 0,
            number,
            world,
            conditions: Vec::new(),
        };
        let mut lines: Vec<Line> = reader.groups(false)?.into_iter().flatten().collect();
        let mut rest = words;
        rest.remove(0);
        match lines.last_mut() {
            Some(last) => last.words.extend(rest),
            None => return Ok(()),
        }
        for line in lines {
            command(Line { number, ..line }, name, world, out, false)?;
        }
        return Ok(());
    }
    let mut args = Vec::new();
    for word in words {
        args.push(match word {
            Word::Text(text) => Arg::Text(text),
            Word::Block(groups) => Arg::List(Rc::new(build(groups, name, world)?)),
            Word::Commands(list) => Arg::List(list),
        });
    }
    let mut command = Command::new(args, name.map(|name| (name.clone(), number)))
        .map_err(|message| Problem(number, message))?;
    command.settle();
    out.push(Rc::new(command));
    Ok(())
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.get(self.at).copied()
    }
    fn after(&self, count: usize) -> Option<u8> {
        self.text.get(self.at + count).copied()
    }

    fn take(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.at += 1;
        if byte == b'\n' {
            self.number += 1;
        }
        Some(byte)
    }

    fn counts(&self) -> bool {
        self.conditions.iter().all(|&(now, _)| now)
    }

    /// Skip what is between words: spaces, and line ends after a backslash.
    fn skip_spaces(&mut self) {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\r') => {
                    self.take();
                }
                Some(b'\\') if self.after(1) == Some(b'\n') => {
                    self.take();
                    self.take();
                }
                _ => return,
            }
        }
    }

    /// The commands up to the end, or, `inside` braces, to the closing one.
    fn groups(&mut self, inside: bool) -> Result<Vec<Vec<Line>>, Problem> {
        let mut groups: Vec<Vec<Line>> = Vec::new();
        let mut group: Vec<Line> = Vec::new();
        let depth = self.conditions.len();
        // Whether there is a command in this line, which a `;` can come after.
        let mut begun = false;
        loop {
            self.skip_spaces();
            match self.peek() {
                None if inside => return Err(syntax(self.number)),
                None => break,
                Some(b'\n') => {
                    self.take();
                    begun = false;
                    groups.push(std::mem::take(&mut group));
                }
                Some(b';') if !begun => return Err(syntax(self.number)),
                Some(b';') => {
                    self.take();
                }
                Some(b'}') if inside => {
                    self.take();
                    break;
                }
                Some(b'{' | b'}') => return Err(syntax(self.number)),
                Some(b'#') => self.skip_line(),
                Some(b'%') if self.after(1).is_some_and(|byte| byte.is_ascii_alphabetic()) => {
                    self.directive()?
                }
                _ => {
                    begun = true;
                    if let Some(line) = self.line()?.filter(|_| self.counts()) {
                        group.push(line);
                    }
                }
            }
        }
        groups.push(group);
        if inside && self.conditions.len() != depth {
            return Err(syntax(self.number));
        }
        groups.retain(|group| !group.is_empty());
        Ok(groups)
    }

    fn skip_line(&mut self) {
        while self.peek().is_some_and(|byte| byte != b'\n') {
            self.take();
        }
    }

    /// `%if` and what goes with it, or `%hidden`.
    fn directive(&mut self) -> Result<(), Problem> {
        let number = self.number;
        let start = self.at;
        while self
            .peek()
            .is_some_and(|byte| byte == b'%' || byte.is_ascii_alphabetic())
        {
            self.take();
        }
        let word = &self.text[start..self.at];
        match word {
            b"%hidden" => {
                self.skip_spaces();
                let word = self.word()?;
                let Some(Word::Text(word)) = word else {
                    return Err(syntax(number));
                };
                let (name, value) = word.split_once('=').ok_or_else(|| syntax(number))?;
                if self.counts() {
                    self.world.assign(name, value, true);
                }
            }
            b"%if" | b"%elif" => {
                let more = word == b"%elif";
                self.skip_spaces();
                if matches!(self.peek(), None | Some(b'\n')) {
                    return Err(syntax(number));
                }
                let condition = if self.peek() == Some(b'#') {
                    let mut out = Vec::new();
                    if self.after(1) == Some(b'{') {
                        self.format(&mut out);
                    } else {
                        self.skip_line();
                        self.take();
                    }
                    if out.is_empty() {
                        return Err(syntax(self.number));
                    }
                    crate::text::from_bytes(&out)
                } else {
                    let Some(Word::Text(condition)) = self.word()? else {
                        return Err(syntax(number));
                    };
                    condition
                };
                let before = if more {
                    self.conditions.pop().ok_or_else(|| syntax(number))?
                } else {
                    (false, false)
                };
                let holds = self.counts() && !before.1 && self.world.holds(&condition);
                self.conditions.push((holds, before.1 || holds));
            }
            b"%else" => {
                let (_, before) = self.conditions.pop().ok_or_else(|| syntax(number))?;
                self.conditions.push((!before, true));
            }
            b"%endif" => {
                self.conditions.pop().ok_or_else(|| syntax(number))?;
            }
            _ => return Err(syntax(number)),
        }
        Ok(())
    }

    /// One command, or an assignment, which is carried out at once.
    fn line(&mut self) -> Result<Option<Line>, Problem> {
        let number = self.number;
        let mut words = Vec::new();
        let assigns = {
            let rest = &self.text[self.at..];
            let name = rest
                .iter()
                .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
                .count();
            name > 0 && rest.get(name) == Some(&b'=') && !rest[0].is_ascii_digit()
        };
        loop {
            self.skip_spaces();
            match self.peek() {
                None | Some(b'\n' | b';' | b'}') => break,
                Some(b'#') => self.skip_line(),
                Some(b'%') if self.after(1).is_some_and(|byte| byte.is_ascii_alphabetic()) => {
                    return Err(syntax(self.number))
                }
                _ => words.extend(self.word()?),
            }
        }
        if words.is_empty() && self.peek() == Some(b'{')
            || matches!(words.first(), Some(Word::Block(_)))
        {
            return Err(syntax(number));
        }
        if let (true, Some(Word::Text(first))) = (assigns, words.first()) {
            if let Some((name, value)) = first.split_once('=').filter(|_| self.counts()) {
                self.world
                    .assign(name, &crate::text::with_values(value), false);
            }
            words.remove(0);
        }
        Ok(if words.is_empty() {
            None
        } else {
            Some(Line { number, words })
        })
    }

    fn word(&mut self) -> Result<Option<Word>, Problem> {
        if self.peek() == Some(b'{') {
            self.take();
            return Ok(Some(Word::Block(self.groups(true)?)));
        }
        let mut out: Vec<u8> = Vec::new();
        let mut quote = None;
        let mut first = true;
        while let Some(byte) = self.peek() {
            match (byte, quote) {
                (b'\'' | b'"', None) => {
                    quote = Some(byte);
                    self.take();
                }
                (_, Some(end)) if byte == end => {
                    quote = None;
                    self.take();
                }
                (_, Some(b'\'')) if byte != b'\n' => {
                    out.push(byte);
                    self.take();
                }
                (b' ' | b'\t' | b'\n' | b';' | b'}' | b'\r', None) => break,
                (b'\\', _) => {
                    self.take();
                    self.escape(&mut out)?;
                }
                (b'$', _) => {
                    self.take();
                    self.dollar(&mut out)?;
                }
                (b'~', None) if first => {
                    self.take();
                    self.tilde(&mut out)?;
                }
                (b'~', Some(_)) if first => {
                    self.take();
                    self.tilde(&mut out)?;
                }
                (b'\n', Some(_)) => {
                    out.push(byte);
                    // Lines within quotes are not counted.
                    self.at += 1;
                    while quote == Some(b'"') && matches!(self.peek(), Some(b' ' | b'\t')) {
                        self.take();
                    }
                }
                _ => {
                    out.push(byte);
                    self.take();
                }
            }
            if !matches!(byte, b'"' | b'\'') {
                first = false;
            }
        }
        Ok(Some(Word::Text(crate::text::from_bytes(&out))))
    }

    /// A format without quotes, up to its closing brace.
    fn format(&mut self, out: &mut Vec<u8>) {
        let mut depth = 0;
        while let Some(byte) = self.peek() {
            if byte == b'\n' {
                return;
            }
            out.push(byte);
            self.take();
            match byte {
                b'#' if self.peek() == Some(b'{') => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                return;
            }
        }
    }

    fn escape(&mut self, out: &mut Vec<u8>) -> Result<(), Problem> {
        let number = self.number;
        let Some(byte) = self.take() else {
            return Ok(());
        };
        let digits = |reader: &mut Self, count: usize| {
            let text = reader
                .text
                .get(reader.at..reader.at + count)
                .and_then(|text| std::str::from_utf8(text).ok());
            let c = text
                .and_then(|text| u32::from_str_radix(text, 16).ok())
                .and_then(char::from_u32);
            reader.at += count;
            c.ok_or_else(|| Problem(number, format!("invalid \\{} argument", char::from(byte))))
        };
        match byte {
            b'\n' => {}
            b'a' => out.push(7),
            b'b' => out.push(8),
            b'e' => out.push(0x1b),
            b'f' => out.push(12),
            b's' => out.push(b' '),
            b'v' => out.push(11),
            b'r' => out.push(b'\r'),
            b'n' => out.push(b'\n'),
            b't' => out.push(b'\t'),
            b'u' => out.extend(digits(self, 4)?.encode_utf8(&mut [0; 4]).bytes()),
            b'U' => out.extend(digits(self, 8)?.encode_utf8(&mut [0; 4]).bytes()),
            b'0'..=b'7' => {
                let more: Vec<u8> = [self.peek(), self.after(1)].into_iter().flatten().collect();
                let [second @ b'0'..=b'7', third @ b'0'..=b'7'] = more[..] else {
                    return Err(Problem(number, "invalid octal escape".to_owned()));
                };
                self.at += 2;
                out.push(
                    ((u32::from(byte - b'0') << 6)
                        + (u32::from(second - b'0') << 3)
                        + u32::from(third - b'0')) as u8,
                );
            }
            byte => out.push(byte),
        }
        Ok(())
    }

    fn dollar(&mut self, out: &mut Vec<u8>) -> Result<(), Problem> {
        let number = self.number;
        let braces = self.peek() == Some(b'{');
        if braces {
            self.take();
        }
        let mut name = String::new();
        loop {
            match self.peek() {
                Some(byte) if byte == b'_' || byte.is_ascii_alphanumeric() => {
                    name.push(char::from(byte));
                    self.take();
                }
                // The line goes on, and so does the name.
                Some(b'\\') if self.after(1) == Some(b'\n') => {
                    self.take();
                    self.take();
                }
                _ => break,
            }
        }
        if braces {
            if self.peek() != Some(b'}') {
                return Err(Problem(number, "invalid environment variable".to_owned()));
            }
            self.take();
        } else if name.is_empty() {
            if self.peek().is_none() {
                return Err(syntax(self.number));
            }
            out.push(b'$');
            return Ok(());
        }
        out.extend(crate::text::to_bytes(
            &self.world.variable(&name).unwrap_or_default(),
        ));
        Ok(())
    }

    fn tilde(&mut self, out: &mut Vec<u8>) -> Result<(), Problem> {
        let start = self.at;
        while self.peek().is_some_and(|byte| {
            !matches!(
                byte,
                b'/' | b' ' | b'\t' | b'\n' | b'"' | b'\'' | b';' | b'}'
            )
        }) {
            self.take();
        }
        let user = String::from_utf8_lossy(&self.text[start..self.at]).into_owned();
        match self.world.home(&user) {
            Some(home) => out.extend(home.bytes()),
            None => {
                out.push(b'~');
                out.extend(user.bytes());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::{as_value, typed_over, with_values};

    struct Nothing;
    impl World for Nothing {
        fn variable(&self, _: &str) -> Option<String> {
            None
        }
        fn assign(&mut self, _: &str, _: &str, _: bool) {}
        fn holds(&mut self, _: &str) -> bool {
            false
        }
        fn home(&self, _: &str) -> Option<String> {
            None
        }
        fn alias(&self, _: &str) -> Option<String> {
            None
        }
    }

    fn commands(text: &str) -> Vec<Rc<Command>> {
        read(text, None, &mut Nothing)
            .unwrap_or_default()
            .0
            .concat()
    }

    #[test]
    fn a_value_stays_one_argument() {
        for value in [
            "-nwork",
            "a; kill-server",
            "\"}'",
            "$HOME ~ #{x} \\",
            "--",
            "\n",
        ] {
            let [set] = &commands(&format!("set-buffer {}", as_value(value)))[..] else {
                panic!("{value}: not one command")
            };
            assert_eq!((set.flags.len(), set.rest(0)), (0, vec![value.to_owned()]));
            // The commands within commands are read later.
            let [test] = &commands(&format!(
                "if-shell -F 1 'set-buffer \"{}\"'",
                as_value(value)
            ))[..] else {
                panic!("{value}: not one command")
            };
            let [set] = &commands(&test.args[1].text())[..] else {
                panic!("{value}: not one command within")
            };
            assert_eq!((set.flags.len(), set.rest(0)), (0, vec![value.to_owned()]));
            // And a hook is kept as text.
            let [set] = &commands(&set.text())[..] else {
                panic!("{value}: not one command again")
            };
            assert_eq!((set.flags.len(), set.rest(0)), (0, vec![value.to_owned()]));
        }
    }

    #[test]
    fn what_is_typed_is_read() {
        assert_eq!(with_values(&as_value("a\u{10fd0a}")), "a\u{fffd}");
        let first = as_value("a;b");
        assert_eq!(with_values(&first), "a;b");
        assert_eq!(typed_over(&first, "a;b"), first);
        assert_eq!(typed_over(&first, "a;b;c"), format!("{first};c"));
        assert_eq!(typed_over(&first, ";a;b"), format!(";{first}"));
        assert_eq!(typed_over(&first, ";"), ";");
        assert_eq!(typed_over(";", ";"), ";");
    }
}
