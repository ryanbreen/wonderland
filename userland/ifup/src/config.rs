//! interfaces(5): the file, the files it names, and their stanzas.
use bu_netcfg::{glob, read};
use std::{
    ffi::OsStr,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirEntryExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

/// The lines of all files together.
const LINES: usize = 65536;

#[derive(Clone, Default)]
pub struct Stanza {
    pub family: Vec<u8>,
    pub method: Vec<u8>,
    /// The options and the commands, in their order. Each option is there once,
    /// with the values of its repetitions on lines of their own.
    pub lines: Vec<(Vec<u8>, Vec<u8>)>,
    /// The loopback interface that no file defines.
    pub implicit: bool,
    /// Whether an address with a prefix length hides the ones after it.
    pub hidden: bool,
}
impl Stanza {
    /// The first value of an option.
    pub fn option(&self, name: &str) -> Option<&[u8]> {
        self.whole(name)?.split(|b| *b == b'\n').next()
    }
    /// All values of an option, on lines of their own.
    pub fn whole(&self, name: &str) -> Option<&[u8]> {
        let line = self.lines.iter().find(|o| o.0 == name.as_bytes())?;
        Some(&line.1)
    }
    pub fn options(&self) -> impl Iterator<Item = &(Vec<u8>, Vec<u8>)> {
        self.lines.iter().filter(|l| !hook(&l.0))
    }
    pub fn hooks(&self) -> impl Iterator<Item = &(Vec<u8>, Vec<u8>)> {
        self.lines.iter().filter(|l| hook(&l.0))
    }
    /// Take an option or a command, after the ones that are there.
    pub fn add(&mut self, name: &[u8], value: &[u8]) {
        let name: &[u8] = match name {
            b"post-up" => b"up",
            b"pre-down" => b"down",
            _ => name,
        };
        match self.lines.iter_mut().find(|o| o.0 == name) {
            Some((_, old)) if !hook(name) => {
                old.push(b'\n');
                old.extend(value);
            }
            _ => self.lines.push((name.to_vec(), value.to_vec())),
        }
    }
    /// Give an option this value alone, in its place.
    pub fn set(&mut self, name: &str, value: &[u8]) {
        match self.lines.iter_mut().find(|o| o.0 == name.as_bytes()) {
            Some((_, old)) => *old = value.to_vec(),
            None => self.lines.push((name.as_bytes().to_vec(), value.to_vec())),
        }
    }
}
/// Whether the value of an option is a command.
pub fn hook(name: &[u8]) -> bool {
    matches!(
        name,
        b"pre-up" | b"up" | b"post-up" | b"down" | b"pre-down" | b"post-down"
    )
}

#[derive(Default)]
pub struct Mapping {
    pub patterns: Vec<Vec<u8>>,
    pub script: Option<Vec<u8>>,
    /// The lines for the script's input.
    pub input: Vec<u8>,
}

#[derive(Default)]
pub struct Config {
    /// The stanzas in the order of the files, under their logical names.
    pub stanzas: Vec<(Vec<u8>, Stanza)>,
    pub mappings: Vec<Mapping>,
    /// The classes of the allow- lines, "auto" among them.
    classes: Vec<(Vec<u8>, Vec<Vec<u8>>)>,
    pub renames: Vec<Vec<u8>>,
    pub no_auto_down: Vec<Vec<u8>>,
    pub no_scripts: Vec<Vec<u8>>,
}
impl Config {
    pub fn named(&self, logical: &[u8]) -> impl Iterator<Item = &Stanza> {
        let logical = logical.to_vec();
        self.stanzas
            .iter()
            .filter(move |s| s.0 == logical)
            .map(|s| &s.1)
    }
    pub fn class(&self, name: &[u8]) -> &[Vec<u8>] {
        let class = self.classes.iter().find(|c| c.0 == name);
        class.map_or(&[], |c| &c.1)
    }
    pub fn allow(&mut self, class: &[u8], name: &[u8], first: bool) {
        let index = self.classes.iter().position(|c| c.0 == class);
        let index = index.unwrap_or_else(|| {
            self.classes.push((class.to_vec(), Vec::new()));
            self.classes.len() - 1
        });
        let names = &mut self.classes[index].1;
        if !names.iter().any(|n| n == name) {
            names.insert(if first { 0 } else { names.len() }, name.to_vec());
        }
    }
}

enum Open {
    Nothing,
    Iface(usize),
    Mapping,
}

pub struct Reader<'a> {
    pub cmd: &'a str,
    pub verbose: bool,
    pub config: Config,
    lines: usize,
    /// The files being read, each by its device and inode.
    chain: Vec<(u64, u64)>,
}
impl<'a> Reader<'a> {
    pub fn new(cmd: &'a str, verbose: bool) -> Self {
        Self {
            cmd,
            verbose,
            config: Config::default(),
            lines: 0,
            chain: Vec::new(),
        }
    }
    /// Write a message, in which file names keep their bytes.
    fn say(&self, parts: &[&[u8]]) {
        say(self.cmd, parts);
    }

    /// Read a file. The error has had its message.
    pub fn file(&mut self, path: &Path) -> Result<(), ()> {
        let name = path.as_os_str().as_bytes();
        let id = match path.metadata() {
            Ok(m) => (m.dev(), m.ino()),
            Err(_) => return Ok(()),
        };
        // A file that includes itself adds nothing.
        if self.chain.contains(&id) {
            return Ok(());
        }
        let data = read(path).map_err(|e| {
            self.say(&[name, b": ", reason(&e).as_bytes()]);
        })?;
        self.chain.push(id);
        let result = self.text(path, &data);
        self.chain.pop();
        result.map_err(|(line, text)| {
            let line = format!(":{line}: ");
            self.say(&[name, line.as_bytes(), &text]);
        })
    }

    fn text(&mut self, path: &Path, data: &[u8]) -> Result<(), (usize, Vec<u8>)> {
        let mut open = Open::Nothing;
        let mut lines = data.split(|b| *b == b'\n').enumerate();
        while let Some((mut at, line)) = lines.next() {
            let first = line.trim_ascii_start();
            // A comment has no continuation.
            if first.is_empty() || first[0] == b'#' {
                continue;
            }
            let mut line = first.to_vec();
            while line.ends_with(b"\\") {
                line.pop();
                let Some((next, more)) = lines.next() else {
                    break;
                };
                at = next;
                line.extend(more);
            }
            self.lines += 1;
            if self.lines > LINES {
                return Err((at + 1, b"too many configuration lines".to_vec()));
            }
            self.line(path, line.trim_ascii(), &mut open, at + 1)
                .map_err(|text| (at + 1, text))?;
        }
        Ok(())
    }

    fn line(
        &mut self,
        path: &Path,
        line: &[u8],
        open: &mut Open,
        number: usize,
    ) -> Result<(), Vec<u8>> {
        let split = line.iter().position(u8::is_ascii_whitespace);
        let (key, value) = line.split_at(split.unwrap_or(line.len()));
        let value = value.trim_ascii();
        let words = || {
            value
                .split(u8::is_ascii_whitespace)
                .filter(|w| !w.is_empty())
        };
        let class = match key {
            b"auto" => Some(&b"auto"[..]),
            _ => key
                .strip_prefix(b"allow-")
                .filter(|class| !class.is_empty()),
        };
        if let Some(class) = class {
            *open = Open::Nothing;
            words().for_each(|name| self.config.allow(class, name, false));
            return Ok(());
        }
        let list = match key {
            b"rename" => Some(&mut self.config.renames),
            b"no-auto-down" => Some(&mut self.config.no_auto_down),
            b"no-scripts" => Some(&mut self.config.no_scripts),
            _ => None,
        };
        if let Some(list) = list {
            *open = Open::Nothing;
            list.extend(words().map(<[u8]>::to_vec));
            return Ok(());
        }
        match key {
            b"source" | b"source-directory" => {
                *open = Open::Nothing;
                self.source(path, value, key != b"source")
            }
            b"iface" => {
                *open = Open::Iface(self.config.stanzas.len());
                self.iface(path, words(), number)
            }
            b"mapping" => {
                *open = Open::Mapping;
                self.config.mappings.push(Mapping {
                    patterns: words().map(<[u8]>::to_vec).collect(),
                    ..Mapping::default()
                });
                Ok(())
            }
            _ if value.is_empty() && !matches!(open, Open::Nothing) => {
                Err(b"option with empty value".to_vec())
            }
            _ => match open {
                Open::Iface(index) => {
                    self.config.stanzas[*index].1.add(key, value);
                    Ok(())
                }
                Open::Mapping => {
                    let mapping = self.config.mappings.last_mut();
                    let mapping = mapping.expect("an open mapping is the last one");
                    match key {
                        b"map" => {
                            mapping.input.extend(value);
                            mapping.input.push(b'\n');
                        }
                        b"script" if mapping.script.is_none() => {
                            mapping.script = Some(value.to_vec());
                        }
                        b"script" => return Err(b"duplicate script in mapping".to_vec()),
                        _ => return Err(b"misplaced option".to_vec()),
                    }
                    Ok(())
                }
                Open::Nothing => Err(b"misplaced option".to_vec()),
            },
        }
    }

    fn iface<'w>(
        &mut self,
        path: &Path,
        mut words: impl Iterator<Item = &'w [u8]>,
        number: usize,
    ) -> Result<(), Vec<u8>> {
        let name = words
            .next()
            .ok_or(&b"too few parameters for iface line"[..])?;
        let mut words = words.peekable();
        let mut take = |known: &dyn Fn(&[u8]) -> bool| words.next_if(|w| known(w));
        let family = take(&|w| crate::methods::family(w));
        let method = family.and_then(|f| take(&|w| crate::methods::known(f, w)));
        let inherits = take(&|w| w == b"inherits").is_some();
        let base = inherits.then(|| words.next());
        let mut stanza = match base {
            None if family.is_none() => {
                return Err(
                    b"unknown or no address type and no inherits keyword specified".to_vec(),
                )
            }
            None if method.is_none() => {
                return Err(b"unknown or no method and no inherits keyword specified".to_vec())
            }
            None => Stanza::default(),
            Some(None) => return Err(b"'inherits' keyword is missing a parameter".to_vec()),
            Some(Some(base)) => {
                let mut bases = self.config.named(base);
                let found = bases.find(|s| family.is_none_or(|f| f == s.family));
                found.cloned().ok_or_else(|| {
                    [
                        &b"unknown iface to inherit from: "[..],
                        base,
                        b" (",
                        family.unwrap_or(b"*"),
                        b")",
                    ]
                    .concat()
                })?
            }
        };
        for (part, word) in [(&mut stanza.family, family), (&mut stanza.method, method)] {
            if let Some(word) = word {
                *part = word.to_vec();
            }
        }
        if let Some(extra) = words.next() {
            let place = format!(":{number}: ");
            let file = path.as_os_str().as_bytes();
            let text = b"extra parameter for the iface line not understood and ignored: ";
            self.say(&[file, place.as_bytes(), text, extra]);
        }
        self.config.stanzas.push((name.to_vec(), stanza));
        Ok(())
    }

    /// Read the files that a source or source-directory line names. A name
    /// without a leading slash belongs to the directory of this file.
    fn source(&mut self, path: &Path, words: &[u8], directory: bool) -> Result<(), Vec<u8>> {
        let mut base = path.parent().unwrap_or(Path::new("")).to_path_buf();
        if base.as_os_str().is_empty() {
            base = ".".into();
        }
        let words = match expand(words, |name| std::env::var_os(OsStr::from_bytes(name))) {
            Ok(words) => words,
            Err(text) => {
                self.say(&[path.as_os_str().as_bytes(), b": ", &text]);
                return Ok(());
            }
        };
        for word in words {
            for found in paths(&base, &word) {
                if !directory {
                    self.included(&found);
                    continue;
                }
                let Ok(entries) = found.read_dir() else {
                    continue;
                };
                if self.verbose {
                    self.say(&[b"reading directory ", found.as_os_str().as_bytes()]);
                }
                let mut names: Vec<_> = entries
                    .flatten()
                    .map(|e| (e.file_name(), e.ino()))
                    .collect();
                names.sort();
                for (name, _) in names {
                    // The names that run-parts(8) takes, too.
                    let plain = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
                    if name.as_bytes().iter().all(plain) {
                        self.included(&found.join(name));
                    }
                }
            }
        }
        Ok(())
    }
    /// An error in an included file ends only that file.
    fn included(&mut self, path: &Path) {
        if !path.exists() {
            return;
        }
        if self.verbose {
            self.say(&[b"parsing file ", path.as_os_str().as_bytes()]);
        }
        let _ = self.file(path);
    }
}

pub fn say(cmd: &str, parts: &[&[u8]]) {
    let text = [cmd.as_bytes(), b": ", &parts.concat(), b"\n"].concat();
    let _ = io::stderr().lock().write_all(&text);
}
pub use bu_diag::file_error as reason;

/// The words of a source line after the shell's expansions of quotes, a
/// leading tilde, and variables. A quoted byte that would mean something in a
/// pattern comes after a backslash. Commands are never run.
fn expand(
    text: &[u8],
    variable: impl Fn(&[u8]) -> Option<std::ffi::OsString>,
) -> Result<Vec<Vec<u8>>, Vec<u8>> {
    let mut words = Vec::new();
    let mut word: Option<Vec<u8>> = None;
    let mut quote = None;
    let mut rest = text;
    while let [byte, tail @ ..] = rest {
        rest = tail;
        let literal = |word: &mut Option<Vec<u8>>, byte| {
            let word = word.get_or_insert_default();
            if matches!(byte, b'*' | b'?' | b'[' | b'\\') {
                word.push(b'\\');
            }
            word.push(byte);
        };
        match (byte, quote) {
            (b'\'', None) | (b'"', None) => {
                quote = Some(*byte);
                word.get_or_insert_default();
            }
            (byte, Some(open)) if *byte == open => quote = None,
            (byte, Some(b'\'')) => literal(&mut word, *byte),
            (b'\\', _) => {
                if let [next, tail @ ..] = rest {
                    literal(&mut word, *next);
                    rest = tail;
                }
            }
            (b'`', _) => return Err(b"a command in a file name is not run".to_vec()),
            (b'$', _) => {
                let (name, tail) = match rest {
                    [b'(', ..] => return Err(b"a command in a file name is not run".to_vec()),
                    [b'{', inner @ ..] => {
                        let end = inner.iter().position(|b| *b == b'}');
                        let end = end.ok_or(&b"missing } in a file name"[..])?;
                        (&inner[..end], &inner[end + 1..])
                    }
                    _ => {
                        let part = |b: &u8| !b.is_ascii_alphanumeric() && *b != b'_';
                        rest.split_at(rest.iter().position(part).unwrap_or(rest.len()))
                    }
                };
                rest = tail;
                if name.is_empty() {
                    literal(&mut word, b'$');
                }
                let value = variable(name).unwrap_or_default();
                for byte in value.as_bytes() {
                    match (byte, quote) {
                        (b' ' | b'\t' | b'\n', None) => words.extend(word.take()),
                        (byte, None) => word.get_or_insert_default().push(*byte),
                        (byte, _) => literal(&mut word, *byte),
                    }
                }
            }
            (b'~', None) if word.is_none() && matches!(rest, [] | [b'/' | b' ', ..]) => {
                let home = variable(b"HOME").unwrap_or_default();
                word = Some(Vec::new());
                home.as_bytes().iter().for_each(|b| literal(&mut word, *b));
            }
            (b' ' | b'\t', None) => words.extend(word.take()),
            (byte, None) => word.get_or_insert_default().push(*byte),
            (byte, Some(_)) => literal(&mut word, *byte),
        }
    }
    if quote.is_some() {
        return Err(b"missing quotation mark in a file name".to_vec());
    }
    words.extend(word);
    Ok(words)
}

/// A pattern for `glob`, which knows no backslash, of one that `expand` made.
/// A quoted byte becomes a set of its own. In a set it is one of the bytes.
fn unquoted(part: &[u8]) -> Vec<u8> {
    let mut set = Vec::new();
    // Where the set starts that the next byte is in.
    let mut open = None;
    let mut bytes = part.iter();
    while let Some(byte) = bytes.next() {
        let quoted = *byte == b'\\';
        let byte = if quoted {
            bytes.next().unwrap_or(byte)
        } else {
            byte
        };
        match (byte, open) {
            (b'*' | b'?' | b'[', None) if quoted => set.extend([b'[', *byte, b']']),
            (b'[', None) => {
                set.push(b'[');
                open = Some(set.len());
            }
            // A set has one byte at least, so it does not end at once.
            (b']', Some(start)) if set.len() > start => {
                set.push(b']');
                open = None;
            }
            _ => set.push(*byte),
        }
    }
    set
}

/// The files that match a pattern, in order. A name without pattern bytes
/// stands for itself.
fn paths(base: &Path, pattern: &[u8]) -> Vec<PathBuf> {
    let start = if pattern.starts_with(b"/") {
        PathBuf::from("/")
    } else {
        base.to_path_buf()
    };
    let mut found = vec![start];
    for part in pattern.split(|b| *b == b'/').filter(|p| !p.is_empty()) {
        let special = |(at, b): (usize, &u8)| {
            matches!(b, b'*' | b'?' | b'[') && (at == 0 || part[at - 1] != b'\\')
        };
        if !part.iter().enumerate().any(special) {
            let mut name = Vec::new();
            let mut bytes = part.iter();
            while let Some(byte) = bytes.next() {
                name.push(if *byte == b'\\' {
                    *bytes.next().unwrap_or(byte)
                } else {
                    *byte
                });
            }
            for path in &mut found {
                path.push(OsStr::from_bytes(&name));
            }
            continue;
        }
        let set = unquoted(part);
        found = found
            .iter()
            .flat_map(|dir| {
                let entries = dir.read_dir().into_iter().flatten().flatten();
                let mut names: Vec<_> = entries.map(|e| e.file_name()).collect();
                // A leading dot must stand in the pattern.
                names.retain(|n| {
                    let name = n.as_bytes();
                    (name[0] != b'.' || set[0] == b'.') && glob(&set, name)
                });
                names.sort();
                names.into_iter().map(|n| dir.join(n)).collect::<Vec<_>>()
            })
            .collect();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(text: &str) -> Vec<String> {
        let variable = |name: &[u8]| (name == b"X").then(|| "a b*".into());
        let words = expand(text.as_bytes(), variable).unwrap();
        let text = |w| String::from_utf8(w).unwrap();
        words.into_iter().map(text).collect()
    }

    #[test]
    fn a_source_line_expands_as_in_a_shell() {
        assert_eq!(words("one  /two/*"), ["one", "/two/*"]);
        assert_eq!(words("'a *' b\"$X\"c"), ["a \\*", "ba b\\*c"]);
        assert_eq!(words("$X/${X}"), ["a", "b*/a", "b*"]);
        assert_eq!(words("a\\ b '' $none"), ["a b", ""]);
        for text in ["$(id)", "`id`", "'x", "${X"] {
            assert!(expand(text.as_bytes(), |_| None).is_err(), "{text}");
        }
    }

    #[test]
    fn a_quoted_name_is_the_same_file() {
        let dir = std::env::temp_dir().join(format!("ifup-source-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for name in ["a", "b*", "bb"] {
            std::fs::write(dir.join(name), "").unwrap();
        }
        let full = dir.to_str().unwrap();
        for (line, names) in [
            (format!("\"{full}/a\""), &["a"][..]),
            (format!("'{full}/a'"), &["a"]),
            (format!("{full}/\"a\""), &["a"]),
            (format!("{full}/\\a"), &["a"]),
            ("'a'".to_owned(), &["a"]),
            (format!("'{full}/b*'"), &["b*"]),
            (format!("\"{full}/\"b*"), &["b*", "bb"]),
            (format!("\"{full}/\"b'*'"), &["b*"]),
            (format!("{full}/[b]'*'"), &["b*"]),
            (format!("{full}/b['*'x]"), &["b*"]),
            (format!("{full}/b[\\*b]"), &["b*", "bb"]),
            (format!("{full}/[a'?[']"), &["a"]),
        ] {
            let words = expand(line.as_bytes(), |_| None).unwrap();
            assert_eq!(words.len(), 1, "{line}");
            let wanted: Vec<_> = names.iter().map(|name| dir.join(name)).collect();
            assert_eq!(paths(&dir, &words[0]), wanted, "{line}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn parse(text: &str) -> Result<Config, (usize, String)> {
        let mut reader = Reader::new("ifup", false);
        match reader.text(Path::new("f"), text.as_bytes()) {
            Ok(()) => Ok(reader.config),
            Err((line, text)) => Err((line, String::from_utf8(text).unwrap())),
        }
    }

    #[test]
    fn stanzas_inherit_and_repeat() {
        let config = parse(
            "iface b inet static\n mtu 1\n up x\niface d inherits b\n mtu 2\n up \\\n y\n\
             iface d inet6 auto\nallow-hotplug d\nauto d d\n",
        )
        .unwrap();
        let stanzas: Vec<_> = config.named(b"d").collect();
        assert_eq!(stanzas.len(), 2);
        let first = stanzas[0];
        assert_eq!(
            (&first.family[..], &first.method[..]),
            (&b"inet"[..], &b"static"[..])
        );
        let options: Vec<_> = first.options().collect();
        assert_eq!(options, [&(b"mtu".to_vec(), b"1\n2".to_vec())]);
        assert_eq!(first.option("mtu"), Some(&b"1"[..]));
        let hooks: Vec<_> = first.hooks().map(|h| &h.1[..]).collect();
        assert_eq!(hooks, [b"x", b"y"]);
        assert_eq!(config.class(b"auto").len(), 1);
        assert_eq!(config.class(b"hotplug").len(), 1);
    }

    // The words and the line numbers of the reference.
    #[test]
    fn wrong_lines() {
        for (text, line, error) in [
            (" address 1\n", 1, "misplaced option"),
            (
                "iface d inet static\n address\n",
                2,
                "option with empty value",
            ),
            (
                "iface d inet \\\n nosuch \\\n x\n",
                3,
                "unknown or no method and no inherits keyword specified",
            ),
            ("\niface\n", 2, "too few parameters for iface line"),
            (
                "mapping d\n script a\n script b\n",
                3,
                "duplicate script in mapping",
            ),
            (
                "iface d inherits x\n",
                1,
                "unknown iface to inherit from: x (*)",
            ),
        ] {
            assert_eq!(parse(text).err(), Some((line, error.to_owned())));
        }
    }
}
