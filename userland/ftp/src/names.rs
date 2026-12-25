//! The words of a line, and the names of files: patterns, and the changes that
//! `case`, `ntrans`, and `nmap` make.
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

/// The words of a line of commands, and where each begins in it. A line that
/// starts with `!` or `$` has that sign for its first word. An empty word ends
/// the line.
pub fn words(line: &[u8]) -> Vec<(Vec<u8>, usize)> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let mut found = Vec::new();
    let mut at = 0;
    loop {
        at += line[at..].iter().take_while(|b| blank(b)).count();
        let start = at;
        if found.is_empty() && matches!(line.get(at), Some(b'!' | b'$')) {
            at += 1;
            found.push((line[start..at].to_vec(), start));
            continue;
        }
        let mut word = Vec::new();
        let mut quoted = false;
        while let Some(&b) = line.get(at).filter(|b| quoted || !blank(b)) {
            at += 1;
            match b {
                b'"' => quoted = !quoted,
                b'\\' if !quoted => {
                    word.extend(line.get(at));
                    at += 1;
                }
                _ => word.push(b),
            }
        }
        at = at.min(line.len());
        if word.is_empty() {
            return found;
        }
        found.push((word, start));
    }
}

/// The changes to the name of a file that has no other one.
#[derive(Default)]
pub struct Changes {
    /// A name with capital letters only gets small ones.
    pub case: bool,
    /// Characters, and what each becomes. One without a counterpart goes away.
    pub ntrans: Option<(Vec<u8>, Vec<u8>)>,
    /// A pattern, and the name for what it finds.
    pub nmap: Option<(Vec<u8>, Vec<u8>)>,
}
impl Changes {
    /// The name for a file that a transfer brings here.
    pub fn arriving(&self, name: &[u8]) -> Vec<u8> {
        if self.case && !name.iter().any(u8::is_ascii_lowercase) {
            return self.leaving(&name.to_ascii_lowercase());
        }
        self.leaving(name)
    }
    /// The name for a file that a transfer takes to the server.
    pub fn leaving(&self, name: &[u8]) -> Vec<u8> {
        let mut name = name.to_vec();
        if let Some((from, to)) = &self.ntrans {
            name = name
                .iter()
                .filter_map(|b| match from.iter().position(|c| c == b) {
                    Some(at) => to.get(at).copied(),
                    None => Some(*b),
                })
                .collect();
        }
        match &self.nmap {
            Some((from, to)) => mapped(&name, from, to),
            None => name,
        }
    }
}

/// The parts of a name that `$1` to `$9` in a pattern stand for. Each part goes
/// up to the next character of the pattern.
fn parts<'a>(name: &'a [u8], pattern: &[u8]) -> [Option<&'a [u8]>; 10] {
    let mut found = [None; 10];
    found[0] = Some(name);
    let mut rest = name;
    let mut pattern = pattern.iter().copied().peekable();
    while let Some(b) = pattern.next() {
        let literal = match (b, pattern.peek()) {
            (b'$', Some(digit @ b'1'..=b'9')) => {
                let slot = usize::from(digit - b'0');
                pattern.next();
                let mut ahead = pattern.clone();
                let stop = match ahead.next() {
                    Some(b'\\') => ahead.next(),
                    other => other,
                };
                let end = rest.iter().position(|b| Some(*b) == stop);
                let (part, after) = rest.split_at(end.unwrap_or(rest.len()));
                found[slot] = Some(part);
                rest = after;
                continue;
            }
            (b'\\', Some(_)) => pattern.next().unwrap(),
            _ => b,
        };
        match rest.split_first() {
            Some((first, after)) if *first == literal => rest = after,
            _ => break,
        }
    }
    found
}

/// `nmap`: brackets hold two texts, and the second counts if the first is empty.
fn mapped(name: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let found = parts(name, from);
    // The texts of a pair in brackets, while one is open.
    let mut pair: Option<Vec<Vec<u8>>> = None;
    let mut out = Vec::new();
    let mut bytes = to.iter().copied().peekable();
    while let Some(b) = bytes.next() {
        let text = match (b, &mut pair, bytes.peek()) {
            (b'\\', _, Some(_)) => vec![bytes.next().unwrap()],
            (b'$', _, Some(digit @ b'0'..=b'9')) => {
                let slot = usize::from(digit - b'0');
                bytes.next();
                found[slot].unwrap_or_default().to_vec()
            }
            (b'[', None, _) => {
                pair = Some(vec![Vec::new()]);
                continue;
            }
            (b',', Some(texts), _) => {
                texts.push(Vec::new());
                continue;
            }
            (b']', Some(texts), _) => {
                let text = texts.iter().find(|text| !text.is_empty());
                out.extend(text.into_iter().flatten());
                pair = None;
                continue;
            }
            _ => vec![b],
        };
        pair.as_mut()
            .and_then(|texts| texts.last_mut())
            .unwrap_or(&mut out)
            .extend(text);
    }
    if pair.is_some() {
        bu_sys::println!("nmap: unbalanced brackets");
        return name.to_vec();
    }
    if out.is_empty() {
        return name.to_vec();
    }
    out
}

/// The texts that the first pair of braces in a pattern stands for, with those
/// of the other pairs.
fn braces(pattern: &[u8]) -> Vec<Vec<u8>> {
    let whole = || vec![pattern.to_vec()];
    let Some(open) = pattern.iter().position(|b| *b == b'{') else {
        return whole();
    };
    let mut depth = 0;
    let mut cuts = vec![open];
    for (at, b) in pattern.iter().enumerate().skip(open) {
        match b {
            b'{' => depth += 1,
            b',' if depth == 1 => cuts.push(at),
            b'}' if depth == 1 => {
                cuts.push(at);
                depth = 0;
                break;
            }
            b'}' => depth -= 1,
            _ => {}
        }
    }
    let end = cuts[cuts.len() - 1];
    // `{}` is a name of its own, as in csh(1).
    if depth != 0 || end == open + 1 {
        return whole();
    }
    let (head, tail) = (&pattern[..open], &pattern[end + 1..]);
    cuts.windows(2)
        .flat_map(|cut| braces(&[head, &pattern[cut[0] + 1..cut[1]], tail].concat()))
        .collect()
}

fn home(text: &[u8]) -> Option<Vec<u8>> {
    let rest = text.strip_prefix(b"~")?;
    let (user, path) = rest.split_at(rest.iter().position(|b| *b == b'/').unwrap_or(rest.len()));
    let own = || std::env::var_os("HOME").map(OsStringExt::into_vec);
    let folder = if user.is_empty() {
        own().or_else(own_home)
    } else {
        bu_sys::accounts::user(user).map(|user| user.home)
    }?;
    Some([&folder[..], path].concat())
}
/// The home that the account of this process has.
pub fn own_home() -> Option<Vec<u8>> {
    bu_sys::accounts::user_by_id(bu_sys::user_ids().0).map(|user| user.home)
}

/// The names of files here that a pattern stands for, or the pattern itself if
/// there are none.
pub fn local(pattern: &[u8]) -> Vec<Vec<u8>> {
    let found: Vec<_> = braces(pattern)
        .into_iter()
        .flat_map(|text| {
            let text = home(&text).unwrap_or(text);
            files(&text).unwrap_or_else(|| vec![text])
        })
        .collect();
    found
}
fn is_wild(text: &[u8]) -> bool {
    text.iter().any(|b| matches!(b, b'*' | b'?' | b'['))
}
/// The files that `*`, `?`, and `[]` find. Nothing means a text without them,
/// or that no file has such a name.
fn files(text: &[u8]) -> Option<Vec<Vec<u8>>> {
    if !is_wild(text) {
        return None;
    }
    let mut found = vec![Vec::new()];
    let mut parts = text.split(|b| *b == b'/').peekable();
    while let Some(part) = parts.next() {
        let mut next = Vec::new();
        for path in found {
            let folder: &[u8] = if path.is_empty() { b"." } else { &path };
            let mut names = vec![part.to_vec()];
            if is_wild(part) {
                names = entries(folder, part).unwrap_or_default();
            }
            next.extend(names.into_iter().map(|name| [&path[..], &name].concat()));
        }
        let last = parts.peek().is_none();
        next.retain(|path| {
            fs::symlink_metadata(OsStr::from_bytes(path)).is_ok() || path.is_empty()
        });
        if !last {
            next.iter_mut().for_each(|path| path.push(b'/'));
        }
        found = next;
    }
    (!found.is_empty()).then_some(found)
}
fn entries(folder: &[u8], pattern: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(OsStr::from_bytes(folder))? {
        let name = entry?.file_name().into_vec();
        let hidden = name.starts_with(b".") && !pattern.starts_with(b".");
        if !hidden && bu_walk::matches_bytes(pattern, &name, false) {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
}

/// The names for `runique`: this one with a number after it, also when there is
/// no such file yet.
pub fn numbered(name: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    (1..=99).map(move |number| [name, format!(".{number}").as_bytes()].concat())
}
pub fn is_free(name: &[u8]) -> bool {
    fs::symlink_metadata(OsStr::from_bytes(name)).is_err()
}

/// A file that a server names in its list for a pattern.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub path: Vec<u8>,
    /// The name stands for no other file. One that fits only without a look at
    /// capital letters does not say which file it is: some servers do not tell
    /// them from small ones, and on others it can be a file of a directory.
    pub sure: bool,
}
/// The file that a name in a list stands for. `alone` tells that the list has no
/// other name. Nothing means that the user did not ask for it.
///
/// A name that fits the pattern is the path as it is, and so is one in a
/// directory that fits. Some servers leave the directory out of the names. It
/// comes back if the pattern says which one it is: one plain word that names a
/// directory, whose list holds more than the word itself, or one directory
/// without wildcards before the last slash, as in `old/*.txt`.
pub fn listed(pattern: &[u8], name: &[u8], alone: bool) -> Option<Found> {
    let texts = braces(pattern);
    let (word, found) = (steps(pattern), steps(name));
    let last = *found.last()?;
    let bare = found.len() == 1 && !name.starts_with(b"/");
    let plain = texts == [pattern] && !is_wild(pattern);
    // `.` leaves nothing to put before a name.
    if bare && plain && (!word.is_empty() || pattern.starts_with(b"/")) {
        let own = word.last().filter(|_| alone && !pattern.ends_with(b"/"));
        if let Some(own) = own.filter(|own| own.eq_ignore_ascii_case(last)) {
            // The typed word is this file, or a directory, which no command
            // here takes for a file.
            return Some(Found {
                path: pattern.to_vec(),
                sure: *own == last,
            });
        }
        let folder = pattern.strip_suffix(b"/").unwrap_or(pattern);
        return (!is_hidden(last)).then(|| Found {
            path: [folder, b"/", last].concat(),
            sure: true,
        });
    }
    let path = [one_folder(&texts).filter(|_| bare).unwrap_or(b""), name].concat();
    let fits = |fold| texts.iter().any(|text| stands_for(text, &path, fold));
    let sure = fits(false);
    fits(true).then_some(Found { path, sure })
}
/// The user of a pattern that starts with `~` or `~NAME`, with that mark.
pub fn tilde(pattern: &[u8]) -> Option<&[u8]> {
    let user = pattern.split(|b| *b == b'/').next()?;
    let plain = !is_wild(user) && !user.contains(&b'{');
    (user.starts_with(b"~") && plain).then_some(user)
}
/// The path in a reply to PWD: RFC 959 doubles each quotation mark in it.
pub fn quoted(reply: &[u8]) -> Option<Vec<u8>> {
    if !reply.starts_with(b"2") {
        return None;
    }
    let mut rest = &reply[reply.iter().position(|b| *b == b'"')? + 1..];
    let mut path = Vec::new();
    loop {
        let end = rest.iter().position(|b| *b == b'"')?;
        path.extend(&rest[..end]);
        rest = &rest[end + 1..];
        if rest.first() != Some(&b'"') {
            return path.starts_with(b"/").then_some(path);
        }
        path.push(b'"');
        rest = &rest[1..];
    }
}

/// The directory, with its slash, that all the texts of a pattern look in, if
/// it has no wildcards.
fn one_folder(texts: &[Vec<u8>]) -> Option<&[u8]> {
    let mut folders = texts.iter().map(|text| {
        let end = text.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
        &text[..end]
    });
    let first = folders.next()?;
    let one = !is_wild(first) && folders.all(|folder| folder == first);
    let files = texts.iter().all(|text| !text.ends_with(b"/"));
    (one && files).then_some(first)
}
/// The parts of a path that say where it goes.
fn steps(path: &[u8]) -> Vec<&[u8]> {
    let parts = path.split(|b| *b == b'/');
    parts.filter(|part| !matches!(*part, b"" | b".")).collect()
}
fn is_hidden(name: &[u8]) -> bool {
    name.starts_with(b".")
}
/// Whether a pattern without braces stands for a path, or for the directory
/// that it is in. One that ends with a slash is only a directory. `fold` takes
/// capital letters for small ones.
fn stands_for(pattern: &[u8], name: &[u8], fold: bool) -> bool {
    let fits = |pattern: &[u8], name: &[u8]| {
        pattern == name
            || name != b".."
                && (!is_hidden(name) || is_hidden(pattern))
                && bu_walk::matches_bytes(pattern, name, fold)
    };
    let (wanted, found) = (steps(pattern), steps(name));
    let folder = pattern.ends_with(b"/");
    let inside = found.len() == wanted.len() + 1
        && (folder || !is_wild(pattern))
        && found.last().is_some_and(|last| !is_hidden(last));
    name.starts_with(b"/") == pattern.starts_with(b"/")
        && (inside || !folder && found.len() == wanted.len())
        && wanted
            .iter()
            .zip(&found)
            .all(|(one, other)| fits(one, other))
}

/// The text of a macro with its words in it: `$0` is its name, and `$1` the
/// first argument. With `$i` in the text, it is there once for each argument.
pub fn expanded(text: &[u8], words: &[Vec<u8>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut round = 1;
    loop {
        let mut loops = false;
        let mut bytes = text.iter().copied().peekable();
        while let Some(b) = bytes.next() {
            match (b, bytes.peek()) {
                (b'\\', Some(_)) => out.push(bytes.next().unwrap()),
                (b'$', Some(b'0'..=b'9')) => {
                    let mut number = 0usize;
                    while let Some(digit @ b'0'..=b'9') = bytes.peek() {
                        number = number
                            .saturating_mul(10)
                            .saturating_add((digit - b'0').into());
                        bytes.next();
                    }
                    out.extend(words.get(number).into_iter().flatten());
                }
                (b'$', Some(b'i')) => {
                    bytes.next();
                    loops = true;
                    out.extend(words.get(round).into_iter().flatten());
                }
                _ => out.push(b),
            }
        }
        round += 1;
        if !loops || round >= words.len() {
            return out;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(line: &[u8]) -> Vec<Vec<u8>> {
        words(line).into_iter().map(|word| word.0).collect()
    }

    #[test]
    fn quotation_marks_and_backslashes_hold_words_together() {
        assert_eq!(list(b"get \"a b\"c d\\ e"), [&b"get"[..], b"a bc", b"d e"]);
        assert_eq!(list(b" $x y"), [&b"$"[..], b"x", b"y"]);
        assert_eq!(list(b"rename \"q\\\"r"), [&b"rename"[..], b"q\\r"]);
        assert_eq!(list(b"put \"\" x"), [b"put"]);
        assert_eq!(list(b"x\\"), [b"x"]);
        assert_eq!(words(b"nmap $1 a  \"b\"")[2].1, 8);
    }

    #[test]
    fn nmap_takes_names_apart() {
        for (name, from, to, wanted) in [
            ("a.txt", "$1.$2", "$2.$1", "txt.a"),
            ("l1", "$1.$2", "$2.$1", ".l1"),
            (
                "myfile.data",
                "$1.$2.$3",
                "[$1,$2].[$2,file]",
                "myfile.data",
            ),
            ("myfile", "$1.$2.$3", "[$1,$2].[$2,file]", "myfile.file"),
            (".myfile", "$1.$2.$3", "[$1,$2].[$2,file]", "myfile.myfile"),
            ("a.txt", "$1.txt", "\\$$1[$2,none]$0", "$anonea.txt"),
            ("b.txt", "$1.$1", "$1", "txt"),
            ("b.txt", "$1b", "$1", "b.txt"),
            ("b.txt", "$1", "[a,b]c$", "ac$"),
            ("a$b", "$1\\$$2", "$2", "b"),
        ] {
            let out = mapped(name.as_bytes(), from.as_bytes(), to.as_bytes());
            assert_eq!(
                String::from_utf8(out).unwrap(),
                wanted,
                "{name} {from} {to}"
            );
        }
    }

    #[test]
    fn a_server_names_only_what_the_pattern_asks_for() {
        for (pattern, name, wanted) in [
            ("*.txt", "a.txt", Some("a.txt")),
            ("*.txt", "A.TXT", Some("A.TXT")),
            ("*.txt", ".ssh/authorized_keys", None),
            ("*.txt", ".txt", None),
            ("*.txt", "a.txt/b", None),
            ("*", "bin/ls", None),
            ("*", ".bashrc", None),
            (".*", ".bashrc", Some(".bashrc")),
            (".*", "..", None),
            ("*", "/etc/passwd", None),
            ("*", "../x", None),
            ("*/*", "a/b", Some("a/b")),
            ("*/*", "../b", None),
            ("../*", "../b", Some("../b")),
            ("/pub/*", "/pub/a", Some("/pub/a")),
            ("{a,b}*", "bc", Some("bc")),
            ("./a", "a", Some("./a")),
            ("a b", "a b", Some("a b")),
            // The names in a folder, with it and without it.
            ("archive", "archive/report", Some("archive/report")),
            ("archive", "report", Some("archive/report")),
            ("archive", "archive/.x", None),
            ("archive", ".x", None),
            ("archive", "archive/a/b", None),
            ("archive", "other/report", None),
            ("arch*", "report", None),
            (".", "report", Some("report")),
            ("old/arch/", "report", Some("old/arch/report")),
            ("old/arch/", "arch", Some("old/arch/arch")),
            ("/", "report", Some("/report")),
            ("old/a", "a", Some("old/a")),
            ("archive", "archive", Some("archive")),
            // A bare name gets the folder of a pattern that has only one.
            ("old/*.txt", "a.txt", Some("old/a.txt")),
            ("old/*.txt", "b.c", None),
            ("old/*", ".x", None),
            ("/pub/*", "a", Some("/pub/a")),
            ("old/{a,b}", "a", Some("old/a")),
            ("old/{a,b}", "report", None),
            ("o*/*.txt", "a.txt", None),
            ("{old,new}/*.txt", "a.txt", None),
            // A slash at the end means a folder, never a file of that name.
            ("{old,backup}/", "backup", None),
            ("{old,backup}/", "report", None),
            ("{old,backup}/", "old/report", Some("old/report")),
            ("*/", "backup", None),
            ("*/", "old/report", Some("old/report")),
            ("{one,two}.txt", "one.txt", Some("one.txt")),
            ("{one,two}.txt", "two.txt", Some("two.txt")),
            ("{one,two}.txt", "six.txt", None),
            ("{one,two}", "one/a", Some("one/a")),
        ] {
            let found = listed(pattern.as_bytes(), name.as_bytes(), true);
            assert_eq!(
                found.as_ref().map(|found| &found.path[..]),
                wanted.map(str::as_bytes),
                "{pattern} {name}"
            );
        }
        // A capital letter decides what a bare name is, and so do other names.
        for (pattern, name, alone, wanted, sure) in [
            ("archive", "archive", true, "archive", true),
            ("archive", "archive", false, "archive/archive", true),
            ("archive", "ARCHIVE", true, "archive", false),
            ("archive", "ARCHIVE", false, "archive/ARCHIVE", true),
            ("arch*", "archive", true, "archive", true),
            ("arch*", "ARCHIVE", false, "ARCHIVE", false),
            ("{arch*,x}", "ARCHIVE", false, "ARCHIVE", false),
            ("a/*", "A/b", true, "A/b", false),
            ("a/*.txt", "b.txt", true, "a/b.txt", true),
            ("a/*.txt", "B.TXT", true, "a/B.TXT", false),
        ] {
            let found = listed(pattern.as_bytes(), name.as_bytes(), alone);
            let path = wanted.as_bytes().to_vec();
            assert_eq!(found, Some(Found { path, sure }), "{pattern} {name}");
        }
    }

    #[test]
    fn a_macro_repeats_for_each_argument() {
        let args = [&b"m"[..], b"A", b"B"].map(<[u8]>::to_vec);
        assert_eq!(expanded(b"x $i\n", &args), b"x A\nx B\n");
        assert_eq!(
            expanded(b"\\$1 $1 $2$1 $10 $$ $x$0\n", &args),
            b"$1 A BA  $$ $xm\n"
        );
        assert_eq!(expanded(b"x $i\n", &args[..1]), b"x \n");
    }

    #[test]
    fn braces_give_each_text() {
        let texts = braces(b"a{b,c{d,e}}f");
        assert_eq!(texts, [&b"abf"[..], b"acdf", b"acef"]);
        assert_eq!(braces(b"{}"), [b"{}"]);
        assert_eq!(braces(b"a{b"), [b"a{b"]);
    }
}
