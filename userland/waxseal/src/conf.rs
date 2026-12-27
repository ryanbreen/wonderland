//! The settings that a certificate is renewed with, renewal/NAME.conf. The original's
//! files are read, and what this program does not know in them stays as it is.
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Text(String),
    /// With a comma after each, or between them.
    List(Vec<String>),
}
impl Item {
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            Self::List(_) => None,
        }
    }
    /// The texts of a list, or the one text there is.
    pub fn list(&self) -> Vec<String> {
        match self {
            Self::Text(text) => vec![text.clone()],
            Self::List(list) => list.clone(),
        }
    }
}
impl From<&str> for Item {
    fn from(text: &str) -> Self {
        Self::Text(text.into())
    }
}

#[derive(Clone, Debug)]
enum Row {
    /// A comment, an empty line, or a value as the file has it.
    Kept(String),
    Pair(String, Item, Option<String>),
    /// How deep it is, and its name.
    Section(usize, String),
}

/// The names of the sections around a value, from the outermost.
pub type Place<'a> = &'a [&'a str];
/// The options are here.
pub const OPTIONS: Place = &["renewalparams"];
/// The names with their folders are here.
pub const FOLDERS: Place = &["renewalparams", "webroot_map"];

#[derive(Clone, Debug, Default)]
pub struct Conf(Vec<Row>);

/// Whether a value can stand in a file.
pub fn writable(text: &str) -> bool {
    quote(text).is_some()
}
/// A value with the quotes that it needs.
fn quote(text: &str) -> Option<String> {
    let (one, two) = (text.contains('\''), text.contains('"'));
    let edge = |c: char| c.is_whitespace() || matches!(c, '\'' | '"');
    if text.contains("'''") && text.contains("\"\"\"") {
        return None;
    }
    let plain = !text.is_empty()
        && !text.starts_with(edge)
        && !text.ends_with(edge)
        && !text.contains([',', '#']);
    Some(if text.contains(['\n', '\r']) || one && two && !plain {
        // Three quotes, but not those that the text has or ends with.
        let mut own = ["'''", "\"\"\""].into_iter();
        let quotes = own.find(|own| !text.contains(own) && !text.ends_with(&own[..1]))?;
        format!("{quotes}{text}{quotes}")
    } else if plain {
        text.into()
    } else if !two {
        format!("\"{text}\"")
    } else {
        format!("'{text}'")
    })
}

impl Conf {
    /// The reason of an error names the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut rows = Vec::new();
        let mut depth = 0;
        let mut lines = text.lines().enumerate();
        while let Some((index, line)) = lines.next() {
            let bare = line.trim();
            let wrong = |why: &str| format!("line {}: {why}", index + 1);
            if bare.is_empty() || bare.starts_with('#') {
                rows.push(Row::Kept(line.into()));
                continue;
            }
            if bare.starts_with('[') {
                let open = bare.chars().take_while(|c| *c == '[').count();
                let rest = &bare[open..];
                let end = rest
                    .find(']')
                    .ok_or_else(|| wrong("a section without its end"))?;
                let close = rest[end..].chars().take_while(|c| *c == ']').count();
                if open != close || open > depth + 1 {
                    return Err(wrong("the brackets of a section do not fit"));
                }
                depth = open;
                let name = rest[..end].trim().trim_matches(['"', '\'']);
                rows.push(Row::Section(open, name.into()));
                continue;
            }
            let (key, value) = line
                .split_once('=')
                .ok_or_else(|| wrong("a line without \"=\""))?;
            let key = key.trim().trim_matches(['"', '\'']);
            let mut value = value.trim().to_string();
            let mut raw = line.to_string();
            let long = ["'''", "\"\"\""]
                .into_iter()
                .find(|own| value.starts_with(own));
            let item = if let Some(quotes) = long {
                let mut body = value.split_off(3);
                while !body.contains(quotes) {
                    let Some((_, more)) = lines.next() else {
                        return Err(wrong("a value without its last quotes"));
                    };
                    let _ = write!(body, "\n{more}");
                    let _ = write!(raw, "\n{more}");
                }
                let end = body.find(quotes).unwrap_or(0);
                body.truncate(end);
                Item::Text(body)
            } else {
                read(&value).ok_or_else(|| wrong("a value without its last quote"))?
            };
            rows.push(Row::Pair(key.into(), item, Some(raw)));
        }
        Ok(Self(rows))
    }

    /// The rows of a section: from the first one to the one after the last. With its
    /// sections, those count too.
    fn span(&self, place: Place, inner: bool) -> Option<(usize, usize)> {
        let mut path: Vec<&str> = Vec::new();
        let mut begin = place.is_empty().then_some(0);
        for (index, row) in self.0.iter().enumerate() {
            let Row::Section(depth, name) = row else {
                continue;
            };
            if let Some(begin) = begin {
                if !inner || *depth <= place.len() {
                    return Some((begin, index));
                }
            }
            path.truncate(depth - 1);
            path.push(name);
            if path == place {
                begin = Some(index + 1);
            }
        }
        begin.map(|begin| (begin, self.0.len()))
    }
    pub fn all(&self, place: Place) -> Vec<(&str, &Item)> {
        let (from, to) = self.span(place, false).unwrap_or((0, 0));
        let own = self.0[from..to].iter().filter_map(|row| match row {
            Row::Pair(key, item, _) => Some((key.as_str(), item)),
            _ => None,
        });
        own.collect()
    }
    pub fn get(&self, place: Place, key: &str) -> Option<&Item> {
        let own = self.all(place).into_iter();
        own.filter(|(name, _)| *name == key)
            .map(|(_, item)| item)
            .next_back()
    }
    /// Change a value where it is, or add it at the end of its section.
    pub fn set(&mut self, place: Place, key: &str, item: Item) {
        if self.get(place, key) == Some(&item) {
            return;
        }
        if self.span(place, false).is_none() {
            // A section inside another goes to its end.
            let end = match place.split_last() {
                Some((_, above)) if !above.is_empty() => {
                    self.span(above, true).map_or(self.0.len(), |(_, to)| to)
                }
                _ => self.0.len(),
            };
            let name = place.last().copied().unwrap_or_default();
            self.0.insert(end, Row::Section(place.len(), name.into()));
        }
        let (from, to) = self.span(place, false).unwrap_or((0, 0));
        let own = |row: &Row| matches!(row, Row::Pair(name, ..) if name == key);
        if let Some(at) = self.0[from..to].iter().position(own) {
            self.0[from + at] = Row::Pair(key.into(), item, None);
            return;
        }
        // Before the empty lines and comments that belong to what follows.
        let blank = |row: &&Row| matches!(row, Row::Kept(_));
        let blanks = self.0[from..to].iter().rev().take_while(blank).count();
        let at = if to == self.0.len() && blanks == to - from {
            to
        } else {
            to - blanks
        };
        self.0.insert(at, Row::Pair(key.into(), item, None));
    }
    pub fn remove(&mut self, place: Place, key: &str) {
        let (from, to) = self.span(place, false).unwrap_or((0, 0));
        let mut index = 0;
        self.0.retain(|row| {
            index += 1;
            let here = index > from && index <= to;
            !(here && matches!(row, Row::Pair(name, ..) if name == key))
        });
    }
    pub fn remove_section(&mut self, place: Place) {
        if let Some((from, to)) = self.span(place, true) {
            self.0.drain(from - 1..to);
        }
    }
    pub fn comment(&mut self, text: &str) {
        self.0.push(Row::Kept(text.into()));
    }
    pub fn text(&self) -> String {
        let mut out = String::new();
        for row in &self.0 {
            let _ = match row {
                Row::Kept(line) | Row::Pair(_, _, Some(line)) => writeln!(out, "{line}"),
                Row::Section(depth, name) => {
                    writeln!(out, "{}{name}{}", "[".repeat(*depth), "]".repeat(*depth))
                }
                Row::Pair(key, Item::Text(text), None) => {
                    writeln!(out, "{key} = {}", quote(text).unwrap_or_default())
                }
                Row::Pair(key, Item::List(list), None) => {
                    let parts: Vec<_> = list.iter().filter_map(|text| quote(text)).collect();
                    let comma = if parts.len() < 2 { "," } else { "" };
                    writeln!(out, "{key} = {}{comma}", parts.join(", "))
                }
            };
        }
        out
    }
}

/// A value of one line: a text, or a list with commas. A comment can follow.
fn read(value: &str) -> Option<Item> {
    let (mut parts, mut comma) = (Vec::new(), false);
    let mut rest = value;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() || rest.starts_with('#') {
            break;
        }
        if let Some(more) = rest.strip_prefix(',') {
            // A comma alone is an empty list.
            (comma, rest) = (true, more);
            continue;
        }
        let first = rest.chars().next()?;
        let part;
        (part, rest) = if matches!(first, '\'' | '"') {
            rest[1..].split_once(first)?
        } else {
            let end = rest.find([',', '#']).unwrap_or(rest.len());
            (rest[..end].trim_end(), &rest[end..])
        };
        parts.push(part.to_string());
        rest = rest.trim_start();
        if let Some(more) = rest.strip_prefix(',') {
            (comma, rest) = (true, more);
        } else if !rest.is_empty() && !rest.starts_with('#') {
            return None;
        }
    }
    Some(if comma {
        Item::List(parts)
    } else {
        Item::Text(parts.pop().unwrap_or_default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "# renew_before_expiry = 30 days
version = 4.0.0
cert = /c/live/a/cert.pem

# Options used in the renewal process
[renewalparams]
account = 12
renew_hook = '''echo 'a' \"b\"'''
webroot_path = /srv/www, \"/srv/a,b\"  # two
[[webroot_map]]
a.example.com = /srv/www
";

    #[test]
    fn what_is_not_changed_stays() {
        let mut conf = Conf::parse(FILE).unwrap();
        assert_eq!(conf.text(), FILE);
        let hook = conf.get(OPTIONS, "renew_hook").unwrap();
        assert_eq!(hook, &Item::from("echo 'a' \"b\""));
        let folders = conf.get(OPTIONS, "webroot_path").unwrap();
        assert_eq!(folders.list(), ["/srv/www", "/srv/a,b"]);
        assert_eq!(conf.get(&[], "account"), None);
        conf.set(OPTIONS, "account", "13".into());
        conf.set(OPTIONS, "server", "https://a/b".into());
        conf.set(FOLDERS, "b.example.com", "/srv/b".into());
        conf.set(&[], "version", "4.0.0".into());
        let changed = FILE
            .replace("account = 12", "account = 13")
            .replace("[[webroot_map]]", "server = https://a/b\n[[webroot_map]]")
            + "b.example.com = /srv/b\n";
        assert_eq!(conf.text(), changed);
        conf.remove_section(FOLDERS);
        conf.remove(OPTIONS, "webroot_path");
        assert!(conf.all(FOLDERS).is_empty());
        conf.set(FOLDERS, "c.example.com", "/srv/c".into());
        assert!(conf
            .text()
            .ends_with("server = https://a/b\n[[webroot_map]]\nc.example.com = /srv/c\n"));
    }

    /// The quotes are those that Certbot 4.0.0 wrote.
    #[test]
    fn values_with_quotes() {
        for (value, written) in [
            ("echo 'a' \"b\"", "'''echo 'a' \"b\"'''"),
            ("echo 'a'", "\"echo 'a'\""),
            ("echo \"b\"", "'echo \"b\"'"),
            ("echo $HOME ${x}", "echo $HOME ${x}"),
            ("echo a # b", "\"echo a # b\""),
            (" echo lead ", "\" echo lead \""),
            ("echo a, b", "\"echo a, b\""),
            ("echo a\necho b", "'''echo a\necho b'''"),
            ("it's", "it's"),
            ("[x] y", "[x] y"),
            ("a = b", "a = b"),
            ("#x", "\"#x\""),
            ("echo a;b", "echo a;b"),
            ("", "\"\""),
        ] {
            assert_eq!(quote(value).as_deref(), Some(written));
            let conf = Conf::parse(&format!("a = {written}\n")).unwrap();
            assert_eq!(conf.get(&[], "a"), Some(&Item::from(value)), "{written}");
        }
        assert!(!writable("echo '''x''' \"\"\"y"));
    }

    #[test]
    fn files_that_are_no_settings() {
        for bad in ["junk", "[a", "[[a]]", "a = 'b", "a = '''b", "[a]]"] {
            assert!(Conf::parse(bad).is_err(), "{bad}");
        }
    }
}
