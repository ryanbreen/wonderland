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
        println!("nmap: unbalanced brackets");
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
/// The files that `*`, `?`, and `[]` find. Nothing means a text without them,
/// or that no file has such a name.
fn files(text: &[u8]) -> Option<Vec<Vec<u8>>> {
    let wild = |part: &[u8]| part.iter().any(|b| matches!(b, b'*' | b'?' | b'['));
    if !wild(text) {
        return None;
    }
    let mut found = vec![Vec::new()];
    let mut parts = text.split(|b| *b == b'/').peekable();
    while let Some(part) = parts.next() {
        let mut next = Vec::new();
        for path in found {
            let folder: &[u8] = if path.is_empty() { b"." } else { &path };
            let mut names = vec![part.to_vec()];
            if wild(part) {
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

/// A name for `runique`, which no file here has: this one with a number after
/// it, also when there is no such file yet.
pub fn unused(name: &[u8]) -> Option<Vec<u8>> {
    let free = |name: &[u8]| fs::symlink_metadata(OsStr::from_bytes(name)).is_err();
    (1..=99)
        .map(|number| [name, format!(".{number}").as_bytes()].concat())
        .find(|name| free(name))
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
