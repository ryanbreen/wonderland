//! The words of a command line for the completion: where the one before the cursor starts, its
//! text without quotes, a text with them, and the names of files.
use crate::{
    complete::Matches,
    settings::{Settings, Switch},
};
use std::{
    ffi::OsStr,
    fs,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

type Bytes = Vec<u8>;

/// The characters that end a word for the completion, unless
/// `COMP_WORDBREAKS` names others.
pub const BREAKS: &[u8] = b" \t\n\"'@><=;|&(:";

/// Whether a text is a name of a variable.
fn is_name(text: &[u8]) -> bool {
    let starts = |b: &u8| b.is_ascii_alphabetic() || *b == b'_';
    text.first().is_some_and(starts) && text.iter().all(|b| starts(b) || b.is_ascii_digit())
}

/// A word that ends at the cursor, and what can stand there.
#[derive(Debug, Default, PartialEq)]
pub struct Place {
    pub start: usize,
    /// The quote that is open at the cursor, and its place.
    pub quote: Option<(u8, usize)>,
    /// Where the part after the last slash starts.
    pub tail: usize,
    /// Whether the word can be the name of a command.
    pub command: bool,
}

impl Place {
    pub fn find(line: &[u8], breaks: &[u8]) -> Self {
        let mut own = Self::default();
        // The quotes that `$(` in double quotes puts aside.
        let mut outer = Vec::new();
        // Where the word of the shell's language starts, which can have
        // several of the completion's.
        let mut word = 0;
        let mut first = true;
        let mut at = 0;
        while let Some(&b) = line.get(at) {
            let next = line.get(at + 1).copied();
            if let Some((quote, _)) = own.quote {
                if b == b'\\' && quote == b'"' {
                    at += 2;
                    continue;
                }
                if b == quote {
                    own.quote = None;
                } else if quote == b'"' && b == b'$' && next == Some(b'(') {
                    outer.push(own.quote.take());
                    at += 2;
                    (own.start, own.tail, word) = (at, at, at);
                    first = true;
                    continue;
                } else if b == b'/' {
                    own.tail = at + 1;
                }
                at += 1;
                continue;
            }
            match b {
                b'\\' => {
                    at += 2;
                    continue;
                }
                b'"' | b'\'' => {
                    own.quote = Some((b, at));
                    at += 1;
                    continue;
                }
                b'/' => own.tail = at + 1,
                _ => {}
            }
            at += 1;
            let blank = matches!(b, b' ' | b'\t');
            if blank || b"\n;|&()<>`".contains(&b) {
                let before = &line[word..at - 1];
                if b == b')' && !outer.is_empty() {
                    own.quote = outer.pop().flatten();
                }
                first = match b {
                    // An assignment and an open brace come before a command.
                    b' ' | b'\t' if before.is_empty() => first,
                    b' ' | b'\t' => first && (before == b"{" || is_assignment(before)),
                    b'<' | b'>' | b')' => false,
                    b'&' if next == Some(b'>') => false,
                    b'&' | b'|' if before.is_empty() => !line[..at - 1].ends_with(b">"),
                    _ => true,
                };
                word = at;
            }
            if blank || breaks.contains(&b) {
                own.start = at;
            }
            own.tail = own.tail.max(own.start);
        }
        if let Some((_, at)) = own.quote.filter(|(_, at)| *at > own.start) {
            // The text in quotes is a name of its own, except in a path.
            if !line[own.start..at].contains(&b'/') {
                own.start = at;
                own.tail = own.tail.max(at);
            }
        }
        own.command = first && own.start == word;
        own
    }
}

pub fn is_assignment(word: &[u8]) -> bool {
    let equals = word.iter().position(|&b| b == b'=');
    equals.is_some_and(|at| {
        let name = &word[..at];
        is_name(name.strip_suffix(b"+").unwrap_or(name))
    })
}

/// A word without its quotes, of which `open` is one that has no end.
pub fn unquoted(word: &[u8]) -> Bytes {
    let mut out = Vec::new();
    let mut quote = None;
    let mut bytes = word.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        match quote {
            Some(own) if b == own => quote = None,
            Some(b'\'') => out.push(b),
            Some(_) if b == b'\\' && bytes.peek().is_some_and(|b| b"\"\\$`".contains(b)) => {
                out.extend(bytes.next());
            }
            Some(_) => out.push(b),
            None if b == b'\\' => out.extend(bytes.next()),
            None if matches!(b, b'"' | b'\'') => quote = Some(b),
            None => out.push(b),
        }
    }
    out
}

pub fn is_directory(path: &[u8]) -> bool {
    fs::metadata(OsStr::from_bytes(path)).is_ok_and(|file| file.is_dir())
}

pub fn or_here(path: &[u8]) -> &[u8] {
    if path.is_empty() {
        b"."
    } else {
        path
    }
}

/// The names in a directory. One that cannot be read has none.
pub fn names_in(path: &[u8]) -> impl Iterator<Item = Bytes> {
    let files = fs::read_dir(OsStr::from_bytes(or_here(path)));
    let files = files.into_iter().flatten().flatten();
    files.map(|file| file.file_name().into_vec())
}

/// Whether the start of a name is the typed one, for the two settings that
/// let characters stand for each other.
pub fn starts(name: &[u8], typed: &[u8], settings: &Settings) -> bool {
    let any_case = settings.is(Switch::CompletionIgnoreCase);
    let mapped = any_case && settings.is(Switch::CompletionMapCase);
    let same = |a: u8, b: u8| {
        a == b
            || any_case && a.eq_ignore_ascii_case(&b)
            || mapped && matches!((a, b), (b'-', b'_') | (b'_', b'-'))
    };
    name.len() >= typed.len() && name.iter().zip(typed).all(|(a, b)| same(*a, *b))
}

/// The files in a directory whose names start with a text.
pub fn file_names(directory: &[u8], typed: &[u8], settings: &Settings) -> Vec<Bytes> {
    let hidden = settings.is(Switch::MatchHiddenFiles);
    let mut names: Vec<_> = names_in(directory)
        .chain([b".".to_vec(), b"..".to_vec()])
        .filter(|name| {
            let dots = matches!(&name[..], b"." | b"..");
            let shown = typed.starts_with(b".") || !name.starts_with(b".") || hidden && !dots;
            shown && starts(name, typed, settings)
        })
        .collect();
    names.sort_unstable();
    names
}

/// What follows the name of a directory, or nothing if the path is not one.
pub fn slash_of(path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
    if !is_directory(path) {
        return None;
    }
    let file = fs::symlink_metadata(OsStr::from_bytes(path));
    let link = file.is_ok_and(|file| file.is_symlink());
    // The name of a link gets it once the whole name is there.
    let marked = !link || settings.is(Switch::MarkSymlinkedDirectories) || typed;
    let slash = marked && settings.is(Switch::MarkDirectories);
    Some(if slash { b"/" } else { b"" })
}

/// Whether a name has a character that a shell reads as more than itself.
pub fn needs_quotes(name: &[u8]) -> bool {
    name.iter()
        .any(|b| b" \t\n\\\"'`$><=;|&({)[*?!:@#~".contains(b))
}

/// Text as a part of a word, inside a quote or not. `first` is whether the
/// word starts with it.
pub fn quoted(text: &[u8], quote: Option<u8>, first: bool, breaks: &[u8]) -> Bytes {
    // After a backslash a newline would be gone.
    if quote.is_none() && text.contains(&b'\n') {
        return [b"'", &quoted(text, Some(b'\''), first, breaks)[..], b"'"].concat();
    }
    if quote.is_none() && !needs_quotes(text) {
        return text.to_vec();
    }
    let mut out = Vec::new();
    for (i, &b) in text.iter().enumerate() {
        match (quote, b) {
            (Some(b'\''), b'\'') => out.extend(b"'\\''"),
            (Some(b'\''), _) => out.push(b),
            (Some(_), _) => {
                out.extend(b"\"\\$`".contains(&b).then_some(b'\\'));
                out.push(b);
            }
            _ => {
                let special = b" \t\\\"'`$><;|&({})[]*?!^".contains(&b)
                    || b":=@".contains(&b) && breaks.contains(&b)
                    || first && i == 0 && b"~#".contains(&b);
                out.extend(special.then_some(b'\\'));
                out.push(b);
            }
        }
    }
    out
}

/// The character that shows what kind of file this is.
pub fn kind_of(path: &[u8], runs: bool) -> Option<u8> {
    use std::os::unix::fs::FileTypeExt;
    let own = fs::symlink_metadata(OsStr::from_bytes(path))
        .ok()?
        .file_type();
    if is_directory(path) {
        return Some(b'/');
    }
    if own.is_symlink() {
        Some(b'@')
    } else if own.is_socket() {
        Some(b'=')
    } else if own.is_fifo() {
        Some(b'|')
    } else if own.is_char_device() {
        Some(b'%')
    } else if own.is_block_device() {
        Some(b'#')
    } else {
        runs.then_some(b'*')
    }
}

/// The keys of `LS_COLORS` that fit a file, the closest one first.
pub fn kinds(path: &[u8], follows: bool) -> Vec<&'static str> {
    use std::os::unix::fs::{FileTypeExt, PermissionsExt};
    let path = OsStr::from_bytes(path);
    let Ok(mut file) = fs::symlink_metadata(path) else {
        return Vec::new();
    };
    if file.file_type().is_symlink() {
        match fs::metadata(path) {
            Err(_) if follows => return vec!["or"],
            Err(_) => return vec!["or", "ln"],
            Ok(target) if follows => file = target,
            Ok(_) => return vec!["ln"],
        }
    }
    let kind = file.file_type();
    let mode = file.permissions().mode();
    let has = |bits: u32| mode & bits == bits;
    let kinds: &[(bool, &str)] = if kind.is_dir() {
        &[
            (has(0o1002), "tw"),
            (has(0o2), "ow"),
            (has(0o1000), "st"),
            (true, "di"),
        ]
    } else if kind.is_file() {
        &[
            (has(0o4000), "su"),
            (has(0o2000), "sg"),
            (mode & 0o111 != 0, "ex"),
            (true, "fi"),
        ]
    } else {
        &[
            (kind.is_fifo(), "pi"),
            (kind.is_socket(), "so"),
            (kind.is_block_device(), "bd"),
            (kind.is_char_device(), "cd"),
        ]
    };
    let fits = kinds.iter().filter(|(fits, _)| *fits);
    fits.map(|(_, kind)| *kind).collect()
}

/// How a word of a line can be completed.
pub struct Word<'a> {
    pub line: &'a [u8],
    pub place: Place,
    /// The part after the last slash, without its quotes.
    pub typed: Bytes,
    pub settings: &'a Settings,
}

impl<'a> Word<'a> {
    pub fn new(line: &'a [u8], place: Place, settings: &'a Settings) -> Self {
        let typed = match place.quote {
            // A quote from before the last slash is still open there.
            Some((quote, at)) if at < place.tail => {
                unquoted(&[&[quote][..], &line[place.tail..]].concat())
            }
            _ => unquoted(&line[place.tail..]),
        };
        Self {
            line,
            place,
            typed,
            settings,
        }
    }

    pub fn raw(&self) -> &[u8] {
        &self.line[self.place.start..]
    }

    /// Whether the word is one name without a slash.
    pub fn is_simple(&self) -> bool {
        self.place.tail == self.place.start
    }

    /// Whether the sign before the name of a host comes before the word.
    pub fn follows_at(&self) -> bool {
        self.line[..self.place.start].ends_with(b"@")
    }

    /// Matches that replace the last part of the word, or all of a word that
    /// has no slash.
    pub fn matches(&self, names: Vec<Bytes>, suffix: &[u8]) -> Matches {
        let Place {
            start, quote, tail, ..
        } = self.place;
        Matches {
            start,
            head: self.line[start..tail].to_vec(),
            typed: self.typed.len(),
            quote: quote.map(|(quote, _)| quote),
            opens: quote.is_some_and(|(_, at)| at >= tail),
            names,
            suffix: suffix.to_vec(),
            ..Matches::default()
        }
    }

    /// Matches that replace all of the word.
    pub fn whole(&self, names: Vec<Bytes>) -> Matches {
        Matches {
            start: self.place.start,
            quote: self.place.quote.map(|(quote, _)| quote),
            opens: true,
            names,
            suffix: b" ".to_vec(),
            ..Matches::default()
        }
    }

    /// Give a directory its slash.
    pub fn finish(&self, found: &mut Matches) {
        let [name] = &found.names[..] else {
            return;
        };
        let path = [&found.directory[..], name].concat();
        found.suffix = if name.ends_with(b"/") {
            Vec::new()
        } else {
            let slash = slash_of(&path, *name == self.typed, self.settings);
            slash.unwrap_or(b" ").to_vec()
        };
    }
}
