//! Configuration files (config(5ssl)).
use super::{fail, Result};
use std::path::{Path, PathBuf};

/// A section by its name, with its settings in their order.
#[derive(Default)]
pub struct Config {
    sections: Vec<(String, Vec<(String, String)>)>,
    /// $ is a character of a name, unless a brace or a parenthesis follows it.
    dollars: bool,
    absolute: bool,
    folder: Option<String>,
}
/// Files in files.
const DEPTH: usize = 16;
/// The most that a value can have.
const LONGEST: usize = 65536;
const FIRST: &str = "default";

fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
/// Whether a setting or a section can have this name. Spaces are no part of one, except between the
/// words of a section.
fn can_name(text: &str, spaces: bool, dollars: bool) -> bool {
    let signs = b"!#%&*+,-./;?@\\^_|~";
    let fits = |b: u8| {
        let space = spaces && matches!(b, b' ' | b'\t');
        b.is_ascii_alphanumeric() || signs.contains(&b) || space || dollars && b == b'$'
    };
    text.bytes().all(fits)
}
/// What `openssl_conf` can set up, each with a section of its own.
const MODULES: [&str; 7] = [
    "oid_section",
    "engines",
    "providers",
    "ssl_conf",
    "alg_section",
    "stbl_section",
    "random",
];

impl Config {
    pub fn read(path: &Path) -> Result<Self> {
        let mut own = Self::default();
        own.sections.push((FIRST.into(), Vec::new()));
        own.file(path, DEPTH)?;
        Ok(own)
    }
    pub fn parse(text: &str) -> Result<Self> {
        let mut own = Self::default();
        own.sections.push((FIRST.into(), Vec::new()));
        own.lines(text, Path::new("the settings"), DEPTH, &mut FIRST.into())?;
        Ok(own)
    }
    fn file(&mut self, path: &Path, depth: usize) -> Result<()> {
        self.inner(path, depth, &mut FIRST.into())
    }
    fn inner(&mut self, path: &Path, depth: usize, section: &mut String) -> Result<()> {
        let raw = super::files::read(Some(path.as_os_str())).or_else(|e| {
            let why = bu_diag::file_error(&e);
            fail(format!(
                "Can't open \"{}\" for reading, {why}",
                path.display()
            ))
        })?;
        self.lines(&String::from_utf8_lossy(&raw), path, depth, section)
    }
    fn lines(&mut self, text: &str, path: &Path, depth: usize, section: &mut String) -> Result<()> {
        let mut rows = text.lines().enumerate();
        while let Some((at, row)) = rows.next() {
            // A backslash at the end takes the next line in.
            let mut line = row.trim_end_matches('\r').to_string();
            while line.ends_with('\\') && !is_comment(&line) {
                line.pop();
                match rows.next() {
                    Some((_, more)) => line += more.trim_end_matches('\r'),
                    None => break,
                }
            }
            if self.line(&line, depth, section)?.is_none() {
                let place = format!("line {} of config file \"{}\"", at + 1, path.display());
                return fail(format!("Error on {place}"));
            }
        }
        Ok(())
    }
    fn line(&mut self, line: &str, depth: usize, section: &mut String) -> Result<Option<()>> {
        let line = without_comment(line).trim();
        if line.is_empty() {
            return Ok(Some(()));
        }
        if let Some(name) = line.strip_prefix('[') {
            let Some((name, _)) = name.split_once(']') else {
                return Ok(None);
            };
            *section = name.trim().to_string();
            if !can_name(section, true, self.dollars) {
                return Ok(None);
            }
            self.section(section);
            return Ok(Some(()));
        }
        for (word, included) in [(".include", true), (".pragma", false)] {
            let Some(rest) = line.strip_prefix(word) else {
                continue;
            };
            if !rest.starts_with([' ', '\t', '=']) {
                continue;
            }
            let rest = rest.trim_start();
            let rest = rest.strip_prefix('=').unwrap_or(rest).trim();
            let Some(value) = self.expand(rest, section) else {
                return Ok(None);
            };
            return match included {
                true => self.include(&value, depth, section).map(Some),
                false => Ok(self.pragma(&value)),
            };
        }
        let Some((name, value)) = line.split_once('=') else {
            return Ok(None);
        };
        // A setting can go to a section by its name.
        let (place, name) = match name.trim().split_once("::") {
            Some((place, name)) => (place.trim().to_string(), name.trim()),
            None => (section.clone(), name.trim()),
        };
        let Some(value) = self.expand(value.trim(), &place) else {
            return Ok(None);
        };
        if name.is_empty()
            || !can_name(name, false, self.dollars)
            || value.len() > LONGEST
            || value.contains('\0')
        {
            return Ok(None);
        }
        self.section(&place).push((name.into(), value));
        Ok(Some(()))
    }
    fn section(&mut self, name: &str) -> &mut Vec<(String, String)> {
        let at = self.sections.iter().position(|own| own.0 == name);
        let at = at.unwrap_or_else(|| {
            self.sections.push((name.into(), Vec::new()));
            self.sections.len() - 1
        });
        &mut self.sections[at].1
    }
    fn include(&mut self, name: &str, depth: usize, section: &mut String) -> Result<()> {
        let mut path = PathBuf::from(name);
        if path.is_relative() {
            if self.absolute {
                return fail(format!("The path to include is not absolute: {name}"));
            }
            let folder = std::env::var("OPENSSL_CONF_INCLUDE").ok();
            if let Some(folder) = folder.or(self.folder.clone()) {
                path = Path::new(&folder).join(path);
            }
        }
        if depth == 0 {
            return fail("Too many files include each other");
        }
        if !path.is_dir() {
            return self.inner(&path, depth - 1, section);
        }
        let entries = std::fs::read_dir(&path).into_iter().flatten().flatten();
        let mut files: Vec<PathBuf> = entries.map(|own| own.path()).collect();
        files.retain(|own| {
            let end = own.extension();
            end.is_some_and(|end| end == "cnf" || end == "conf") && own.is_file()
        });
        files.sort();
        for path in files {
            self.inner(&path, 0, section)?;
        }
        Ok(())
    }
    fn pragma(&mut self, text: &str) -> Option<()> {
        let (name, value) = text.split_once(':')?;
        let on = matches!(value.trim(), "true" | "on" | "yes" | "1");
        match name.trim() {
            "abspath" => self.absolute = on,
            "dollarid" => self.dollars = on,
            "includedir" => self.folder = Some(value.trim().into()),
            _ => {}
        }
        Some(())
    }
    /// A value with its variables, and without its quotes. None if it names an unknown one.
    fn expand(&self, text: &str, section: &str) -> Option<String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                '\'' | '"' => {
                    let end = rest.find(c).unwrap_or(rest.len());
                    // A backslash counts inside of them as well.
                    let mut own = rest[..end].chars();
                    while let Some(c) = own.next() {
                        out.push(match c {
                            '\\' => own.next().unwrap_or('\\'),
                            c => c,
                        });
                    }
                    rest = rest.get(end + 1..).unwrap_or_default();
                }
                '\\' => {
                    let Some(c) = rest.chars().next() else {
                        break;
                    };
                    rest = &rest[c.len_utf8()..];
                    out.push(match c {
                        'n' => '\n',
                        'r' => '\r',
                        'b' => '\u{8}',
                        't' => '\t',
                        c => c,
                    });
                }
                '$' if !self.dollars || rest.starts_with(['{', '(']) => {
                    let close = match rest.chars().next()? {
                        '{' => Some('}'),
                        '(' => Some(')'),
                        _ => None,
                    };
                    let name = match close {
                        Some(close) => {
                            let (name, after) = rest[1..].split_once(close)?;
                            rest = after;
                            name
                        }
                        None => {
                            let bytes = rest.as_bytes();
                            let word = |from: usize| {
                                let own = bytes[from..].iter().take_while(|b| is_name(**b));
                                from + own.count()
                            };
                            let mut end = word(0);
                            if rest[end..].starts_with("::") {
                                end = word(end + 2);
                            }
                            let (name, after) = rest.split_at(end);
                            rest = after;
                            name
                        }
                    };
                    out += &match name.split_once("::") {
                        Some((place, name)) => self.get(place, name)?,
                        None => self.get(section, name)?,
                    };
                }
                c => out.push(c),
            }
            if out.len() > LONGEST {
                return None;
            }
        }
        Some(out)
    }
    /// A setting of a section, or of the first one, which counts for all of them.
    pub fn get(&self, section: &str, name: &str) -> Option<String> {
        let find = |section: &str| {
            let own = self.sections.iter().find(|own| own.0 == section)?;
            let mut own = own.1.iter().rev();
            own.find(|own| own.0 == name).map(|own| own.1.clone())
        };
        let outside = || match section {
            "ENV" => std::env::var(name).ok(),
            _ => None,
        };
        find(section).or_else(outside).or_else(|| find(FIRST))
    }
    /// Take in the names of object identifiers that the settings add (oid_section), or a file of
    /// theirs (oid_file), which has a number, a short name, and a long one in each line.
    pub fn objects(&self) -> Result<()> {
        if !self.is_set_up() {
            return fail("Error configuring OpenSSL modules");
        }
        if let Some(path) = self.get(FIRST, "oid_file") {
            let raw = super::files::read(Some(path.as_ref())).or_else(|e| {
                let why = bu_diag::file_error(&e);
                fail(format!("Can't open \"{path}\" for reading, {why}"))
            })?;
            for line in String::from_utf8_lossy(&raw).lines().map(str::trim) {
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let (number, names) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
                let names = names.trim_start();
                let (short, long) = names
                    .split_once(char::is_whitespace)
                    .unwrap_or((names, names));
                if short.is_empty() || !bu_tls::x509::add(number, short, long.trim()) {
                    return fail(format!("problem creating object {line} of {path}"));
                }
            }
        }
        let Some(section) = self.get(FIRST, "oid_section") else {
            return Ok(());
        };
        let Some(all) = self.all(&section) else {
            return fail(format!("problem loading oid section {section}"));
        };
        for (name, text) in all {
            // The long name, if there is one, stands ahead of the number.
            let (long, number) = text.rsplit_once(',').unwrap_or((name, text));
            if !bu_tls::x509::add(number.trim(), name, long.trim()) {
                return fail(format!("problem creating object {name}={text}"));
            }
        }
        Ok(())
    }
    /// Whether every part that the setting `openssl_conf` names is known and has its section.
    fn is_set_up(&self) -> bool {
        let Some(first) = self.get(FIRST, "openssl_conf") else {
            return true;
        };
        let known = |(name, section): &(String, String)| {
            // What stands behind a period only tells two of them apart.
            let name = name.split('.').next().unwrap_or_default();
            let own = self.all(section);
            MODULES.contains(&name)
                && own.is_some_and(|own| {
                    let places = matches!(name, "providers" | "ssl_conf" | "engines");
                    let there = own.iter().all(|own| self.all(&own.1).is_some());
                    (!places || there) && (name != "ssl_conf" || !own.is_empty())
                })
        };
        self.all(&first).is_some_and(|own| own.iter().all(known))
    }
    /// All of a section in its order.
    pub fn all(&self, section: &str) -> Option<&[(String, String)]> {
        let mut own = self.sections.iter();
        own.find(|own| own.0 == section).map(|own| &own.1[..])
    }
}
fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}
/// A line up to the first # that is in no quotes.
fn without_comment(line: &str) -> &str {
    let mut quote = None;
    let mut skip = false;
    for (at, c) in line.char_indices() {
        match (quote, c) {
            _ if skip => skip = false,
            (_, '\\') => skip = true,
            (None, '#') => return &line[..at],
            (None, '\'' | '"') => quote = Some(c),
            (Some(own), c) if own == c => quote = None,
            _ => {}
        }
    }
    line
}

#[test]
fn values_and_variables() {
    let text = "name = top # not this\nlong = one \\\n two\n[ a ]\nx = \"  # in \"side\n\
                y=$x-${long}$(b::none)\ny = \\$x\\n\n[b]\nz = $a::y\nnone=\n";
    // What is used before it is there is an error.
    assert!(Config::parse(text).is_err());
    let own = Config::parse(&text.replace("$(b::none)", "")).unwrap();
    assert_eq!(own.get("a", "x").unwrap(), "  # in side");
    assert_eq!(own.all("a").unwrap()[1].1, "  # in side-one  two");
    assert_eq!(own.get("b", "z").unwrap(), "$x\n");
    assert_eq!(own.get("b", "name").unwrap(), "top");
    assert!(own.get("b", "nothing").is_none() && own.all("c").is_none());
    for bad in [
        "[a", "word", "= x", "x = ${y", "a b = x", "a:b = x", "[a=b]", "x = \0",
    ] {
        assert!(Config::parse(bad).is_err(), "{bad}");
    }
}
