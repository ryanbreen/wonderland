//! Commands for what was found, and the placeholders in their words.
use super::{order, show::separated};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
        Mutex,
    },
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Text(Vec<u8>),
    /// `{}`
    Path,
    /// `{/}`
    Name,
    /// `{//}`
    Folder,
    /// `{.}`
    Stem,
    /// `{/.}`
    NameStem,
}

/// A word with placeholders.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template(Vec<Part>);

/// Where the name in PATH starts.
fn name_at(path: &[u8]) -> usize {
    path.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)
}

/// PATH up to the last dot of its name, unless the name starts with that.
fn stem(path: &[u8]) -> &[u8] {
    let start = name_at(path);
    let dot = path[start..].iter().rposition(|&b| b == b'.');
    &path[..dot.filter(|&dot| dot > 0).map_or(path.len(), |dot| start + dot)]
}

fn folder(path: &[u8]) -> &[u8] {
    let above = &path[..name_at(path)];
    let end = above.iter().rposition(|&b| b != b'/');
    match end {
        Some(end) => &above[..=end],
        None if above.is_empty() => b".",
        None => b"/",
    }
}

/// Whether MARK is next. Of two braces that close, the second goes with a third.
fn is_next(rest: &[u8], mark: &[u8]) -> bool {
    rest.strip_prefix(mark).is_some_and(|rest| !rest.starts_with(b"}"))
}

impl Template {
    pub fn read(word: &OsStr) -> Self {
        let mut parts = Vec::new();
        let mut text = Vec::new();
        let mut rest = word.as_bytes();
        const KNOWN: [(&[u8], Part); 5] = [
            (b"{}", Part::Path),
            (b"{/}", Part::Name),
            (b"{//}", Part::Folder),
            (b"{.}", Part::Stem),
            (b"{/.}", Part::NameStem),
        ];
        while let Some((&first, tail)) = rest.split_first() {
            if rest.starts_with(b"{{") || rest.starts_with(b"}}") {
                text.push(first);
                rest = &rest[2..];
            } else if let Some((mark, part)) = KNOWN.iter().find(|known| is_next(rest, known.0)) {
                if !text.is_empty() {
                    parts.push(Part::Text(std::mem::take(&mut text)));
                }
                parts.push(part.clone());
                rest = &rest[mark.len()..];
            } else {
                text.push(first);
                rest = tail;
            }
        }
        if !text.is_empty() || parts.is_empty() {
            parts.push(Part::Text(text));
        }
        Self(parts)
    }

    pub fn is_fixed(&self) -> bool {
        !self.0.iter().any(|part| !matches!(part, Part::Text(_)))
    }

    /// Add the word for PATH to OUT.
    pub fn fill(&self, path: &[u8], separator: Option<&[u8]>, out: &mut Vec<u8>) {
        for part in &self.0 {
            let text = match part {
                Part::Text(text) => {
                    out.extend_from_slice(text);
                    continue;
                }
                Part::Path => path,
                Part::Name => &path[name_at(path)..],
                Part::Folder => folder(path),
                Part::Stem => stem(path.strip_prefix(b"./").unwrap_or(path)),
                Part::NameStem => stem(&path[name_at(path)..]),
            };
            out.extend_from_slice(&separated(text, separator));
        }
    }

    fn word(&self, path: &[u8], separator: Option<&[u8]>) -> OsString {
        let mut out = Vec::new();
        self.fill(path, separator, &mut out);
        OsString::from_vec(out)
    }
}

/// The words of a command. If none has a placeholder, the path goes to the end.
pub fn templates(words: &[OsString]) -> Vec<Template> {
    let mut all: Vec<Template> = words.iter().map(|word| Template::read(word)).collect();
    if all.iter().all(Template::is_fixed) {
        all.push(Template(vec![Part::Path]));
    }
    all
}

/// What is wrong with a command for many paths at once.
pub fn check_batch(words: &[Template]) -> Result<(), String> {
    if words.iter().filter(|word| !word.is_fixed()).count() > 1 {
        return Err("a command of '--exec-batch' can have one word with placeholders only".into());
    }
    if !words[0].is_fixed() {
        return Err("the name of a command of '--exec-batch' cannot have a placeholder".into());
    }
    Ok(())
}

fn complain(name: &OsStr, error: &io::Error) {
    let name = name.to_string_lossy();
    let reason = bu_diag::file_error(error);
    match error.kind() {
        io::ErrorKind::NotFound => bu_sys::eprintln!("fd: command not found: {name}"),
        _ => bu_sys::eprintln!("fd: cannot run the command {name}: {reason}"),
    }
}

fn command(words: &[OsString]) -> Command {
    let mut command = Command::new(&words[0]);
    bu_sys::preserve_sigpipe(command.args(&words[1..]));
    command
}

/// Run COMMANDS for one path, up to the first that fails. TOGETHER keeps what they write from
/// that of other threads.
fn one(
    commands: &[Vec<Template>],
    path: &[u8],
    separator: Option<&[u8]>,
    together: Option<&Mutex<()>>,
) -> bool {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut good = true;
    for words in commands {
        let words: Vec<OsString> = words.iter().map(|word| word.word(path, separator)).collect();
        let mut command = command(&words);
        let done = match together {
            None => command.status(),
            Some(_) => command.stdin(Stdio::null()).output().map(|made| {
                out.extend(made.stdout);
                err.extend(made.stderr);
                made.status
            }),
        };
        good = match done {
            Ok(status) => status.success(),
            Err(error) => {
                complain(&words[0], &error);
                false
            }
        };
        if !good {
            break;
        }
    }
    if let Some(Ok(_guard)) = together.map(Mutex::lock) {
        // A reader that is gone leaves nothing else to do.
        let _ = bu_sys::Stdout.write_all(&out);
        let _ = io::stderr().write_all(&err);
    }
    good
}

/// Run COMMANDS for each path that comes, by many threads. False if one of them failed.
pub fn each(
    commands: &[Vec<Template>],
    paths: &Mutex<Receiver<Vec<u8>>>,
    separator: Option<&[u8]>,
    threads: usize,
) -> bool {
    let good = AtomicBool::new(true);
    let guard = Mutex::new(());
    let together = (threads > 1).then_some(&guard);
    let work = || loop {
        let next = paths.lock().ok().and_then(|paths| paths.recv().ok());
        let Some(path) = next else {
            return;
        };
        if !one(commands, &path, separator, together) {
            good.store(false, Ordering::Relaxed);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..threads {
            // Those that could start do it all.
            if std::thread::Builder::new().spawn_scoped(scope, work).is_err() {
                break;
            }
        }
        work();
    });
    good.into_inner()
}

/// How many bytes the words of a command can have.
fn room() -> usize {
    #[cfg(target_os = "linux")]
    let limit = bu_sys::shell::limit(bu_sys::shell::Limit::Stack)
        .ok()
        .map(|[soft, _]| soft.unwrap_or(u64::MAX) / 4);
    #[cfg(not(target_os = "linux"))]
    let limit = bu_sys::configuration::system(0).ok().flatten().map(|limit| limit as u64);
    let limit = limit.unwrap_or(1 << 17).clamp(1 << 17, 1 << 21) as usize;
    let environment: usize = std::env::vars_os().map(|(k, v)| k.len() + v.len() + 10).sum();
    limit.saturating_sub(environment + 4096)
}

/// Run each of COMMANDS for all PATHS, by as few runs as possible, with SIZE paths at most in
/// each if that is not 0. False if one of them failed.
pub fn batch(
    commands: &[Vec<Template>],
    mut paths: Vec<Vec<u8>>,
    separator: Option<&[u8]>,
    size: usize,
) -> bool {
    paths.sort_by(|a, b| order(a, b));
    let room = room();
    let mut good = true;
    for words in commands {
        let place = words.iter().position(|word| !word.is_fixed()).unwrap_or(words.len());
        let fixed = |words: &[Template]| -> Vec<OsString> {
            words.iter().map(|word| word.word(b"", None)).collect()
        };
        let before = fixed(&words[..place]);
        let after = fixed(words.get(place + 1..).unwrap_or_default());
        let own: usize = before.iter().chain(&after).map(|word| word.len() + 9).sum();
        let mut rest = paths.iter().peekable();
        while rest.peek().is_some() {
            let mut all = before.clone();
            let mut used = own;
            let mut count = 0;
            while let Some(path) = rest.peek() {
                let word = words[place].word(path, separator);
                used += word.len() + 9;
                if count > 0 && (used > room || size > 0 && count == size) {
                    break;
                }
                all.push(word);
                count += 1;
                rest.next();
            }
            all.extend(after.iter().cloned());
            good &= match command(&all).status() {
                Ok(status) => status.success(),
                Err(error) => {
                    complain(&all[0], &error);
                    return false;
                }
            };
        }
    }
    good
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_filled() {
        let fill = |word: &str, path: &str| {
            Template::read(OsStr::new(word)).word(path.as_bytes(), None).into_string().unwrap()
        };
        for (word, path, want) in [
            ("{}", "./a/b.c", "./a/b.c"),
            ("{/}", "./a/b.c", "b.c"),
            ("{//}", "./a/b.c", "./a"),
            ("{//}", "b.c", "."),
            ("{//}", "/b.c", "/"),
            ("{//}", "a//b.c", "a"),
            ("{.}", "./a/b.c.d", "a/b.c"),
            ("{/.}", "a/.b", ".b"),
            ("{.}", "a.d/b", "a.d/b"),
            ("x{}y{/}", "a/b", "xa/byb"),
            ("{{}}", "a", "{}"),
            ("{}{", "a", "a{"),
            ("{x}{ }{/..}}", "a", "{x}{ }{/..}"),
            ("{{{}}}", "a", "{{}}"),
            ("{}}", "a", "{}"),
            ("{{{}{{}", "a", "{a{}"),
            ("", "a", ""),
        ] {
            assert_eq!(fill(word, path), want, "{word} {path}");
        }
    }
}
