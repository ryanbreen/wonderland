//! /etc/mke2fs.conf, by mke2fs.conf(5). What that page leaves open comes from
//! runs of Debian 13's mke2fs with files of our own.
use std::{
    io::{Error, ErrorKind, Result},
    path::Path,
};

/// What Debian 13 has in /etc/mke2fs.conf, for a system without that file.
const USUAL: &str = "[defaults]
base_features = sparse_super,large_file,filetype,resize_inode,dir_index,ext_attr
default_mntopts = acl,user_xattr
enable_periodic_fsck = 0
blocksize = 4096
inode_size = 256
inode_ratio = 16384
[fs_types]
ext3 = {
features = has_journal
}
ext4 = {
features = has_journal,extent,huge_file,flex_bg,metadata_csum,metadata_csum_seed,64bit,dir_nlink,extra_isize,orphan_file
}
small = {
blocksize = 1024
inode_ratio = 4096
}
floppy = {
blocksize = 1024
inode_ratio = 8192
}
big = {
inode_ratio = 32768
}
huge = {
inode_ratio = 65536
}
news = {
inode_ratio = 4096
}
largefile = {
inode_ratio = 1048576
blocksize = -1
}
largefile4 = {
inode_ratio = 4194304
blocksize = -1
}
hurd = {
blocksize = 4096
inode_size = 128
warn_y2038_dates = 0
}
";

enum Value {
    Text(String),
    Section(Section),
}
#[derive(Default)]
struct Section(Vec<(String, Value)>);
impl Section {
    /// The first value of a name counts.
    fn text(&self, name: &str) -> Option<&str> {
        self.0.iter().find_map(|(key, value)| match value {
            Value::Text(text) if key == name => Some(text.as_str()),
            _ => None,
        })
    }
    fn section(&self, name: &str) -> Option<&Section> {
        self.0.iter().find_map(|(key, value)| match value {
            Value::Section(section) if key == name => Some(section),
            _ => None,
        })
    }
    /// The section that so many names deep are the last to open.
    fn deepest(&mut self, depth: usize) -> &mut Section {
        if depth == 0 {
            return self;
        }
        let last = self.0.len() - 1;
        match &mut self.0[last].1 {
            Value::Section(section) => section.deepest(depth - 1),
            Value::Text(_) => unreachable!("only a section is opened"),
        }
    }
}

/// The settings, and the types that a filesystem has: its own, and its uses.
#[derive(Default)]
pub struct Conf {
    root: Section,
    pub types: Vec<String>,
}

/// The number of a fault in the file, as the original shows it.
struct Fault(u8);
const SECTION: Fault = Fault(14);
const RELATION: Fault = Fault(15);
const BRACE: Fault = Fault(16);
const NO_VALUE: Fault = Fault(17);

/// One name or value: in quotes, with what a backslash stands for, or up to a
/// space or one of the characters given. Gives the rest too.
fn token<'a>(text: &'a str, ends: &[char]) -> (String, &'a str) {
    let Some(quoted) = text.strip_prefix('"') else {
        let end = text
            .find(|c: char| c.is_ascii_whitespace() || ends.contains(&c))
            .unwrap_or(text.len());
        return (text[..end].to_owned(), &text[end..]);
    };
    let mut value = String::new();
    let mut chars = quoted.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return (value, &quoted[i + 1..]),
            '\\' => match chars.next() {
                Some((_, 'n')) => value.push('\n'),
                Some((_, 't')) => value.push('\t'),
                Some((_, 'b')) => value.push('\x08'),
                Some((_, c)) => value.push(c),
                None => {}
            },
            c => value.push(c),
        }
    }
    (value, "")
}

fn parse(text: &str) -> std::result::Result<Section, (usize, Fault)> {
    let mut root = Section::default();
    // How deep the open sections are, and a name whose brace is yet to come.
    let mut depth = 0;
    let mut waiting: Option<String> = None;
    for (number, line) in text.lines().enumerate() {
        let fault = |fault| (number + 1, fault);
        let line = line.trim();
        if line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some(name) = waiting.take() {
            if line != "{" {
                return Err(fault(NO_VALUE));
            }
            let section = Value::Section(Section::default());
            root.deepest(depth).0.push((name, section));
            depth += 1;
            continue;
        }
        if depth < 2 {
            if let Some(rest) = line.strip_prefix('[') {
                let (name, _) = rest.split_once(']').ok_or(fault(SECTION))?;
                // A section that is opened again goes on.
                let old = root.0.iter().position(|(key, _)| key == name);
                let section = match old {
                    Some(i) => root.0.remove(i),
                    None => (name.to_owned(), Value::Section(Section::default())),
                };
                root.0.push(section);
                depth = 1;
                continue;
            }
        }
        if depth == 0 {
            // Before the first section, nothing is read.
            continue;
        }
        if line.starts_with('}') {
            if depth < 2 {
                return Err(fault(BRACE));
            }
            depth -= 1;
            continue;
        }
        let (name, rest) = token(line, &['=']);
        let rest = rest.trim_start().strip_prefix('=');
        let value = rest.ok_or(fault(RELATION))?.trim_start();
        let name = name.trim_end_matches('*').to_owned();
        if value.is_empty() {
            waiting = Some(name);
            continue;
        }
        if value == "{" {
            let section = Value::Section(Section::default());
            root.deepest(depth).0.push((name, section));
            depth += 1;
            continue;
        }
        let quoted = value.starts_with('"');
        let (value, rest) = token(value, &[]);
        let rest = rest.trim_start();
        if !quoted && !rest.is_empty() && !rest.starts_with([';', '#']) {
            return Err(fault(RELATION));
        }
        root.deepest(depth).0.push((name, Value::Text(value)));
    }
    match waiting {
        Some(_) => Err((text.lines().count() + 1, NO_VALUE)),
        None => Ok(root),
    }
}

/// What a boolean is, by the words that mke2fs.conf(5) lists.
fn truth(text: &str) -> Option<bool> {
    let words = [
        ["yes", "y", "true", "t", "1", "on"],
        ["no", "n", "false", "nil", "0", "off"],
    ];
    let known = |list: &[&str]| list.iter().any(|word| word.eq_ignore_ascii_case(text));
    match (known(&words[0]), known(&words[1])) {
        (true, _) => Some(true),
        (_, true) => Some(false),
        _ => None,
    }
}

impl Conf {
    /// Read the file that MKE2FS_CONFIG or else the system names.
    pub fn read() -> Result<Self> {
        let path = std::env::var_os("MKE2FS_CONFIG").unwrap_or("/etc/mke2fs.conf".into());
        let path = Path::new(&path);
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => USUAL.to_owned(),
            Err(e) => {
                let why = bu_diag::file_error(&e);
                return Err(Error::other(format!("{}: {why}", path.display())));
            }
        };
        let root = parse(&text).map_err(|(line, Fault(code))| {
            Error::new(
                ErrorKind::InvalidData,
                format!(
                    "Syntax error in mke2fs config file ({}, line #{line})\n\tUnknown code prof {code}",
                    path.display()
                ),
            )
        })?;
        Ok(Self {
            root,
            types: Vec::new(),
        })
    }
    fn section(&self, name: &str) -> Option<&Section> {
        self.root.section(name)
    }
    fn of_type(&self, name: &str) -> Option<&Section> {
        self.section("fs_types")?.section(name)
    }
    /// Whether a type has any setting.
    pub fn defines(&self, name: &str) -> bool {
        self.of_type(name)
            .is_some_and(|section| !section.0.is_empty())
    }
    /// A setting that is only among the defaults, or only of one device.
    pub fn usual(&self, name: &str) -> Option<&str> {
        self.section("defaults")?.text(name)
    }
    pub fn device(&self, device: &str, name: &str) -> Option<&str> {
        self.section("devices")?.section(device)?.text(name)
    }
    /// What each of the types says, in their order.
    pub fn each<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        let types = self.types.iter();
        types.filter_map(move |kind| self.of_type(kind)?.text(name))
    }
    /// The last of the types to say something decides, and else the defaults.
    pub fn text<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        self.each(name).last().or_else(|| self.usual(name))
    }
    fn wrong(name: &str, value: &str) -> Error {
        Error::other(format!("invalid {name} in mke2fs.conf - {value}"))
    }
    /// Milliseconds to wait for an answer, or -1 for as long as it takes.
    pub fn delay(&self) -> Result<i32> {
        let text = self
            .section("options")
            .and_then(|s| s.text("proceed_delay"));
        let Some(text) = text else {
            return Ok(-1);
        };
        let seconds: i32 = text
            .parse()
            .map_err(|_| Self::wrong("proceed_delay", text))?;
        Ok(if seconds > 0 {
            seconds.saturating_mul(1000)
        } else {
            -1
        })
    }
    pub fn number(&self, name: &str) -> Result<Option<i64>> {
        let Some(text) = self.text(name) else {
            return Ok(None);
        };
        let number = match text.strip_prefix("0x") {
            Some(digits) => i64::from_str_radix(digits, 16),
            None => text.parse(),
        };
        number.map(Some).map_err(|_| Self::wrong(name, text))
    }
    pub fn share(&self, name: &str) -> Result<Option<f64>> {
        let Some(text) = self.text(name) else {
            return Ok(None);
        };
        text.parse().map(Some).map_err(|_| Self::wrong(name, text))
    }
    pub fn truth(&self, name: &str) -> Result<Option<bool>> {
        let Some(text) = self.text(name) else {
            return Ok(None);
        };
        truth(text).map(Some).ok_or_else(|| Self::wrong(name, text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conf(text: &str, types: &[&str]) -> Conf {
        Conf {
            root: parse(text).unwrap_or_else(|(line, _)| panic!("line {line}")),
            types: types.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn later_types_decide_and_first_values_count() {
        let text = "x = 9\n[defaults]\n a = 1 # one\n a = 2\n b*=\"3 \\\"4\" 5\n[fs_types]\n\
                    s = {\n a = 0x10\n in = {\n a = 7\n }\n}\ns = {\n b = 8\n}\nt =\n{\nb = no\n}\n\
                    e = {\n}\n[defaults]\nc = 6";
        let c = conf(text, &["s", "none", "t"]);
        assert_eq!(c.number("a").unwrap(), Some(16));
        assert_eq!(c.truth("b").unwrap(), Some(false));
        assert_eq!(c.usual("b"), Some("3 \"4"));
        assert_eq!(c.text("c"), Some("6"));
        assert_eq!(c.text("x"), None);
        assert!(c.defines("t") && !c.defines("e") && !c.defines("none"));
        assert!(conf(text, &[]).number("b").is_err());
    }

    #[test]
    fn faults_have_their_line_and_number() {
        for (text, line, code) in [
            ("\n[a", 2, 14),
            ("[a]\nb c", 2, 15),
            ("[a]\nb = c d", 2, 15),
            ("[a]\n}", 2, 16),
            ("[a]\nb =\n", 3, 17),
        ] {
            let fault = parse(text).err().map(|(line, Fault(code))| (line, code));
            assert_eq!(fault, Some((line, code)), "{text:?}");
        }
        assert!(parse(USUAL).is_ok());
    }
}
