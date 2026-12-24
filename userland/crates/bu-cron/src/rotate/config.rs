//! The configuration of logrotate(8): global directives, then blocks that name logs.
//!
//! A wrong line in a block drops that block. A wrong line outside of one drops what its
//! file has named so far. Both are reported, and the other files still count.
use super::{account, Reporter};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Interval {
    Size(u64),
    Hourly,
    Daily,
    /// The day of the week, with 7 for every seven days.
    Weekly(u8),
    Monthly,
    Yearly,
}
/// The attributes of a new file. What is absent comes from the old one.
#[derive(Clone, Copy, Default)]
pub struct Owner {
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
}
#[derive(Clone, Default)]
pub struct Scripts {
    pub first: Option<Vec<u8>>,
    pub last: Option<Vec<u8>>,
    pub before: Option<Vec<u8>>,
    pub after: Option<Vec<u8>>,
    pub remove: Option<Vec<u8>>,
}
#[derive(Clone)]
pub struct Rule {
    pub interval: Interval,
    /// `None` keeps every generation.
    pub keep: Option<u32>,
    pub start: u32,
    pub min: u64,
    pub max: Option<u64>,
    pub min_age: u64,
    pub max_age: Option<u64>,
    pub create: Option<Owner>,
    pub copy: bool,
    pub truncate: bool,
    pub rename_copy: bool,
    pub empty: bool,
    pub missing: bool,
    pub links: bool,
    pub once: bool,
    pub shared: bool,
    pub compress: bool,
    pub delay: bool,
    pub compress_with: Vec<u8>,
    pub uncompress_with: Vec<u8>,
    pub compress_suffix: Vec<u8>,
    pub compress_options: Option<Vec<u8>>,
    pub dated: bool,
    pub yesterday: bool,
    pub hour_ago: bool,
    pub date_format: Option<Vec<u8>>,
    pub extension: Option<Vec<u8>>,
    pub add_extension: Option<Vec<u8>>,
    pub old_dir: Option<Vec<u8>>,
    pub create_old_dir: Option<Owner>,
    pub mail: Option<Vec<u8>>,
    pub mail_first: bool,
    pub shred: bool,
    pub shred_cycles: Option<u32>,
    pub user: Option<(u32, u32)>,
    pub scripts: Scripts,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            interval: Interval::Size(1 << 20),
            keep: Some(0),
            start: 1,
            min: 0,
            max: None,
            min_age: 0,
            max_age: None,
            create: None,
            copy: false,
            truncate: false,
            rename_copy: false,
            empty: true,
            missing: false,
            links: false,
            once: false,
            shared: false,
            compress: false,
            delay: false,
            compress_with: b"/bin/gzip".to_vec(),
            uncompress_with: b"/bin/gunzip".to_vec(),
            compress_suffix: b".gz".to_vec(),
            compress_options: None,
            dated: false,
            yesterday: false,
            hour_ago: false,
            date_format: None,
            extension: None,
            add_extension: None,
            old_dir: None,
            create_old_dir: None,
            mail: None,
            mail_first: false,
            shred: false,
            shred_cycles: None,
            user: None,
            scripts: Scripts::default(),
        }
    }
}
impl Rule {
    /// The folder for the archives of a log in `parent`.
    pub fn folder(&self, parent: &Path) -> PathBuf {
        self.old_dir
            .as_ref()
            .map_or_else(|| parent.to_owned(), |d| parent.join(OsStr::from_bytes(d)))
    }
}
/// The logs of one block, with the names as they are written there.
pub struct Set {
    pub pattern: Vec<u8>,
    pub paths: Vec<PathBuf>,
    pub rule: Rule,
    /// The line of the opening brace.
    line: usize,
}
/// The name of the folder of a log, which is `.` for a bare name.
pub fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

const TABOO: [&[u8]; 20] = [
    b"*,v",
    b"*.bak",
    b"*.cfsaved",
    b"*.disabled",
    b"*.dpkg-bak",
    b"*.dpkg-del",
    b"*.dpkg-dist",
    b"*.dpkg-new",
    b"*.dpkg-old",
    b"*.dpkg-tmp",
    b"*.new",
    b"*.old",
    b"*.orig",
    b"*.rhn-cfg-tmp-*",
    b"*.rpmnew",
    b"*.rpmorig",
    b"*.rpmsave",
    b"*.swp",
    b"*~",
    b"*.ucf-*",
];
const LIMIT: u64 = 16 << 20;

pub struct Reader<'a, 'b> {
    pub report: &'a mut Reporter<'b>,
    pub sets: Vec<Set>,
    pub rule: Rule,
    pub debug: bool,
    seen: BTreeSet<PathBuf>,
    taboo: Vec<Vec<u8>>,
}
/// Bytes of one file, with the number of the current line.
struct Text<'t> {
    data: &'t [u8],
    at: usize,
    line: usize,
}
impl<'t> Text<'t> {
    fn peek(&self) -> Option<u8> {
        self.data.get(self.at).copied()
    }
    fn step(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.at += 1;
        self.line += usize::from(b == b'\n');
        Some(b)
    }
    fn blanks(&mut self) {
        while self.peek().is_some_and(|b| b.is_ascii_whitespace()) {
            self.step();
        }
    }
    /// What is left of the line, without the newline, which stays.
    fn rest(&mut self) -> &'t [u8] {
        let tail = &self.data[self.at..];
        let n = tail.iter().position(|&b| b == b'\n').unwrap_or(tail.len());
        self.at += n;
        &tail[..n]
    }
    /// The lines up to endscript, after a newline, as the shell gets them.
    fn script(&mut self) -> Option<Vec<u8>> {
        self.rest();
        let mut out = b"\n".to_vec();
        while self.step().is_some() {
            let line = self.rest();
            if line.trim_ascii() == b"endscript" {
                return Some(out);
            }
            out.extend(line);
            out.push(b'\n');
        }
        None
    }
    /// Go to the end of a block whose rules do not count.
    fn leave(&mut self) {
        loop {
            self.blanks();
            match self.peek() {
                None => return,
                Some(b'}') => {
                    self.step();
                    return;
                }
                Some(_) => {
                    let line = self.rest().trim_ascii();
                    let word = line.split(u8::is_ascii_whitespace).next();
                    if word.is_some_and(is_script) {
                        self.script();
                    } else if line.ends_with(b"}") {
                        return;
                    }
                }
            }
        }
    }
}
fn is_script(word: &[u8]) -> bool {
    matches!(
        word,
        b"firstaction" | b"lastaction" | b"prerotate" | b"postrotate" | b"preremove"
    )
}
type Outcome<T> = Result<T, String>;
fn lossy(s: &[u8]) -> String {
    String::from_utf8_lossy(s).into_owned()
}
fn number(s: &[u8]) -> Option<u64> {
    if !s.first()?.is_ascii_digit() {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn size(key: &str, s: &[u8]) -> Outcome<u64> {
    let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
    let factor = match &s[digits..] {
        b"" => 1,
        b"k" | b"K" => 1 << 10,
        b"M" => 1 << 20,
        b"G" => 1 << 30,
        unit => return Err(format!("unknown unit '{}'", lossy(unit))),
    };
    number(&s[..digits])
        .and_then(|n| n.checked_mul(factor))
        .ok_or_else(|| format!("bad {key} '{}'", lossy(s)))
}
fn count(what: &str, s: &[u8]) -> Outcome<u32> {
    number(s)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n <= 1_000_000)
        .ok_or_else(|| format!("bad {what} '{}'", lossy(s)))
}
fn mode(s: &[u8]) -> Outcome<u32> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|s| u32::from_str_radix(s, 8).ok())
        .filter(|m| *m <= 0o7777)
        .ok_or_else(|| format!("invalid mode '{}'", lossy(s)))
}
fn user(s: &[u8]) -> Outcome<u32> {
    account(b"/etc/passwd", s).ok_or_else(|| format!("unknown user '{}'", lossy(s)))
}
fn group(s: &[u8]) -> Outcome<u32> {
    account(b"/etc/group", s).ok_or_else(|| format!("unknown group '{}'", lossy(s)))
}
fn tokens(s: &[u8]) -> Vec<&[u8]> {
    s.split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .collect()
}
/// `[MODE] [OWNER [GROUP]]`. Two words are an owner and a group.
fn owner(words: &[&[u8]], sole_owner: bool) -> Outcome<Owner> {
    let mut o = Owner::default();
    let names = match words {
        [m, ..] if words.len() != 2 && (!sole_owner || m[0].is_ascii_digit()) => {
            o.mode = Some(mode(m)?);
            &words[1..]
        }
        [m, _] if sole_owner && m[0].is_ascii_digit() => {
            o.mode = Some(mode(m)?);
            &words[1..]
        }
        _ => words,
    };
    match names {
        [] => (),
        [u] => o.uid = Some(user(u)?),
        [u, g] => {
            o.uid = Some(user(u)?);
            o.gid = Some(group(g)?);
        }
        _ => return Err("extra arguments for create".into()),
    }
    Ok(o)
}
/// The words of a block's header. Quotes hold blanks, and a backslash keeps a quote.
fn header(data: &[u8]) -> Outcome<Vec<Vec<u8>>> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        if data[at].is_ascii_whitespace() {
            at += 1;
            continue;
        }
        let quote = Some(data[at]).filter(|b| matches!(b, b'"' | b'\''));
        at += usize::from(quote.is_some());
        let mut word = Vec::new();
        loop {
            match data.get(at) {
                None if quote.is_some() => return Err("unterminated quoted name".into()),
                None => break,
                Some(b) if quote == Some(*b) => {
                    at += 1;
                    break;
                }
                Some(b) if quote.is_none() && b.is_ascii_whitespace() => break,
                Some(b'\\') if data.get(at + 1).is_some_and(|b| Some(*b) == quote) => at += 1,
                _ => (),
            }
            word.push(data[at]);
            at += 1;
        }
        if word.is_empty() || word.contains(&0) || word.contains(&b'\n') {
            return Err("empty or invalid log name".into());
        }
        out.push(word);
    }
    Ok(out)
}
fn is_pattern(s: &[u8]) -> bool {
    s.iter().any(|b| b"*?[\\".contains(b))
}
/// The names that a pattern matches, in order. No pattern matches a leading dot.
fn expand(pattern: &[u8]) -> io::Result<Vec<PathBuf>> {
    let mut found = vec![PathBuf::from(if pattern.starts_with(b"/") {
        "/"
    } else {
        ""
    })];
    for part in pattern.split(|b| *b == b'/').filter(|p| !p.is_empty()) {
        let mut next = Vec::new();
        for base in found {
            if !is_pattern(part) {
                let path = base.join(OsStr::from_bytes(part));
                if fs::symlink_metadata(&path).is_ok() {
                    next.push(path);
                }
                continue;
            }
            let dir = if base.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &base
            };
            let entries = match fs::read_dir(dir) {
                Ok(e) => e,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::NotADirectory
                            | io::ErrorKind::NotFound
                            | io::ErrorKind::PermissionDenied
                    ) =>
                {
                    continue
                }
                Err(e) => return Err(e),
            };
            for entry in entries {
                let name = entry?.file_name();
                let hidden = name.as_bytes().starts_with(b".") && !part.starts_with(b".");
                if !hidden && bu_walk::matches(OsStr::from_bytes(part), &name) {
                    next.push(base.join(name));
                }
            }
        }
        found = next;
    }
    found.sort();
    Ok(found)
}

impl<'a, 'b> Reader<'a, 'b> {
    pub fn new(report: &'a mut Reporter<'b>, debug: bool) -> Self {
        Self {
            report,
            sets: Vec::new(),
            rule: Rule::default(),
            debug,
            seen: BTreeSet::new(),
            taboo: TABOO.iter().map(|t| t.to_vec()).collect(),
        }
    }
    /// Read a file or a folder. False means that something was wrong, and was reported.
    pub fn read(&mut self, path: &Path, depth: usize) -> bool {
        match fs::metadata(path) {
            Err(e) => {
                self.report.error(&format!(
                    "cannot stat {}: {}",
                    path.display(),
                    bu_diag::file_error(&e)
                ));
                false
            }
            Ok(m) if m.is_dir() => self.folder(path, depth),
            Ok(_) => self.file(path, path, depth),
        }
    }
    fn folder(&mut self, path: &Path, depth: usize) -> bool {
        let names = fs::read_dir(path).and_then(|d| {
            d.map(|e| e.map(|e| e.file_name()))
                .collect::<io::Result<Vec<_>>>()
        });
        let mut names = match names {
            Ok(n) => n,
            Err(e) => {
                self.report.error(&format!(
                    "cannot open {}: {}",
                    path.display(),
                    bu_diag::file_error(&e)
                ));
                return false;
            }
        };
        names.sort();
        let mut good = true;
        for name in names {
            let taboo = self
                .taboo
                .iter()
                .find(|t| bu_walk::matches(OsStr::from_bytes(t), &name));
            if let Some(t) = taboo {
                self.report.tell(&format!(
                    "Ignoring {}, because of {} pattern match",
                    name.display(),
                    lossy(t)
                ));
                continue;
            }
            let full = path.join(&name);
            if !fs::metadata(&full).is_ok_and(|m| m.is_file()) {
                self.report.tell(&format!(
                    "Ignoring {} because it's not a regular file.",
                    name.display()
                ));
                continue;
            }
            if !self.file(&full, Path::new(&name), depth) {
                self.report
                    .error(&format!("found error in file {}, skipping", name.display()));
                good = false;
            }
        }
        good
    }
    /// The bytes of a file that only its owner, or root, can change.
    fn bytes(&mut self, path: &Path, name: &Path) -> Option<Vec<u8>> {
        let mut data = Vec::new();
        let opened = OpenOptions::new()
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32)
            .open(path)
            .and_then(|f| Ok((f.metadata()?, f)));
        let (meta, file) = match opened {
            Ok(x) => x,
            Err(e) => {
                self.report.error(&format!(
                    "failed to open config file {}: {}",
                    name.display(),
                    bu_diag::file_error(&e)
                ));
                return None;
            }
        };
        if !meta.is_file() {
            // A stream has no owner to check, and only its reader can name it.
            if meta.is_dir() {
                return None;
            }
        } else {
            if meta.mode() & 0o022 != 0 {
                self.report.warn(&format!(
                    "Potentially dangerous mode on {}: 0{:o}",
                    name.display(),
                    meta.mode() & 0o777
                ));
            }
            if bu_sys::user_ids().1 == 0 {
                if meta.uid() != 0 {
                    self.report.error(&format!(
                        "Ignoring {} because the file owner is wrong (should be root or user with uid 0).",
                        name.display()
                    ));
                    return None;
                }
                if meta.mode() & 0o022 != 0 {
                    self.report.error(&format!(
                        "Ignoring {} because it is writable by group or others.",
                        name.display()
                    ));
                    return None;
                }
            }
        }
        match file.take(LIMIT).read_to_end(&mut data) {
            Ok(_) => Some(data),
            Err(e) => {
                self.report.error(&format!(
                    "failed to read config file {}: {}",
                    name.display(),
                    bu_diag::file_error(&e)
                ));
                None
            }
        }
    }
    fn file(&mut self, path: &Path, name: &Path, depth: usize) -> bool {
        self.report
            .tell(&format!("reading config file {}", name.display()));
        let Some(data) = self.bytes(path, name) else {
            return false;
        };
        let first = self.sets.len();
        let mut text = Text {
            data: &data,
            at: 0,
            line: 1,
        };
        let mut good = true;
        let mut block: Option<Set> = None;
        loop {
            text.blanks();
            let Some(b) = text.peek() else { break };
            let line = text.line;
            let step = match b {
                b'#' => {
                    text.rest();
                    Ok(())
                }
                b'}' => {
                    text.step();
                    match block.take() {
                        None => Err("unexpected }".to_owned()),
                        Some(set) => {
                            good &= self.close(set, name, line);
                            continue;
                        }
                    }
                }
                b'/' | b'"' | b'\'' | b'~' if block.is_some() => {
                    Err("unexpected log filename".to_owned())
                }
                b'/' | b'"' | b'\'' | b'~' => self.open(&mut text).map(|set| block = Some(set)),
                b if b.is_ascii_alphabetic() => {
                    let rule = block.as_mut().map(|s| &mut s.rule);
                    self.directive(&mut text, rule, name, depth)
                        .map(|fine| good &= fine)
                }
                _ => Err(
                    "lines must begin with a keyword or a filename (possibly in double quotes)"
                        .to_owned(),
                ),
            };
            if let Err(message) = step {
                self.at(name, line, &message);
                good = false;
                match block.take() {
                    Some(set) => {
                        self.report
                            .error(&format!("found error in {}, skipping", lossy(&set.pattern)));
                        for path in set.paths {
                            self.seen.remove(&path);
                        }
                        text.leave();
                    }
                    None => {
                        for set in self.sets.drain(first..) {
                            for path in set.paths {
                                self.seen.remove(&path);
                            }
                        }
                        return false;
                    }
                }
            }
        }
        // A last block without its brace still counts, as it does for the reference.
        if let Some(set) = block {
            good &= self.close(set, name, text.line);
        }
        good
    }
    fn at(&mut self, name: &Path, line: usize, message: &str) {
        self.report
            .error(&format!("{}:{line} {message}", name.display()));
    }
    /// The names before a brace. A name that an earlier block has is a mistake.
    fn open(&mut self, text: &mut Text<'_>) -> Outcome<Set> {
        let from = text.at;
        let mut quote = None;
        loop {
            match text.peek() {
                None => return Err("missing '{' after log files definition".into()),
                Some(b'{') if quote.is_none() => break,
                Some(b'\\') if quote.is_some() => {
                    text.step();
                }
                Some(b) if quote == Some(b) => quote = None,
                Some(b @ (b'"' | b'\'')) if quote.is_none() => quote = Some(b),
                _ => (),
            }
            text.step();
        }
        let pattern = text.data[from..text.at].trim_ascii().to_vec();
        let line = text.line;
        text.step();
        let rule = self.rule.clone();
        let mut paths = Vec::new();
        for word in header(&pattern)? {
            let word = home(word);
            let found = if is_pattern(&word) {
                expand(&word).map_err(|e| {
                    format!(
                        "error reading {}: {}",
                        lossy(&word),
                        bu_diag::file_error(&e)
                    )
                })?
            } else {
                Vec::new()
            };
            // A pattern without a match stands for itself, which is then missing.
            let found = if found.is_empty() {
                vec![PathBuf::from(OsStr::from_bytes(&word))]
            } else {
                found
            };
            paths.extend(found);
        }
        paths.retain(|p| !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()));
        Ok(Set {
            pattern,
            paths,
            rule,
            line,
        })
    }
    /// Take a whole block: the names are new, and the folder for archives is there.
    fn close(&mut self, mut set: Set, file: &Path, line: usize) -> bool {
        let mut names = Vec::new();
        for path in std::mem::take(&mut set.paths) {
            if self.seen.contains(&path) || names.contains(&path) {
                if set.rule.once {
                    continue;
                }
                let message = format!("duplicate log entry for {}", path.display());
                self.at(file, set.line, &message);
                return false;
            }
            names.push(path);
        }
        if set.rule.old_dir.is_some() {
            for path in &names {
                if let Err(e) = self.old_dir(&set.rule, parent(path)) {
                    self.at(file, line, &e);
                    return false;
                }
            }
        }
        self.seen.extend(names.iter().cloned());
        set.paths = names;
        self.sets.push(set);
        true
    }
    fn old_dir(&mut self, rule: &Rule, logs: &Path) -> Outcome<()> {
        let dir = rule.folder(logs);
        let wrong = |e: io::Error| {
            format!(
                "error verifying olddir path {}: {}",
                dir.display(),
                bu_diag::file_error(&e)
            )
        };
        // Archives go there by name, so whoever can put a link in the way
        // chooses what root writes.
        if rule.user.is_none() && bu_sys::user_ids().1 == 0 {
            if let Some(open) = loose(&dir, 0).map_err(wrong)? {
                return Err(format!(
                    "olddir path {} is insecure, because an account other than root can change {} (Set \"su\" directive in config file to tell logrotate which user/group should be used for rotation.)",
                    dir.display(),
                    open.display()
                ));
            }
        }
        let meta = match (fs::metadata(&dir), rule.create_old_dir) {
            (Err(e), Some(o)) if e.kind() == io::ErrorKind::NotFound => {
                let mode = o.mode.unwrap_or(0o755);
                let id = |n: Option<u32>| n.map_or("-1".to_owned(), |n| n.to_string());
                self.report.tell(&format!(
                    "creating new directory {} mode = 0{mode:o} uid = {} gid = {}",
                    dir.display(),
                    id(o.uid),
                    id(o.gid)
                ));
                if self.debug {
                    return Ok(());
                }
                make(&dir, mode, o).map_err(|e| {
                    format!(
                        "error creating {}: {}",
                        dir.display(),
                        bu_diag::file_error(&e)
                    )
                })?;
                fs::metadata(&dir).map_err(wrong)?
            }
            (m, _) => m.map_err(wrong)?,
        };
        if !meta.is_dir() {
            return Err(format!("olddir path {} is not a directory", dir.display()));
        }
        // Only a copy can cross to another device.
        let device = fs::metadata(logs).map(|m| m.dev());
        if !rule.copy && !rule.rename_copy && device.is_ok_and(|d| d != meta.dev()) {
            return Err(format!(
                "olddir {} and the log file {} are on different devices",
                dir.display(),
                logs.display()
            ));
        }
        Ok(())
    }
    fn directive(
        &mut self,
        text: &mut Text<'_>,
        block: Option<&mut Rule>,
        name: &Path,
        depth: usize,
    ) -> Outcome<bool> {
        let line = text.line;
        let from = text.at;
        while text.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
            text.step();
        }
        let key = &text.data[from..text.at];
        if let Some(b) = text.peek() {
            if !b.is_ascii_whitespace() && !matches!(b, b'=' | b'}' | b'#') {
                return Err(format!(
                    "keyword '{}' not properly separated, found 0x{b:x}",
                    lossy(key)
                ));
            }
        }
        let inside = block.is_some();
        if key == b"include" {
            if inside {
                return Err("include is not allowed in a log file definition".into());
            }
            let path = home(value(text, "include")?);
            let path = Path::new(OsStr::from_bytes(&path));
            if depth >= 16 {
                return Err("too many nested include directives".into());
            }
            self.report.tell(&format!("including {}", path.display()));
            // An error in there has been reported, and this file goes on.
            return Ok(self.read(path, depth + 1));
        }
        if matches!(key, b"tabooext" | b"taboopat") {
            let list = value(text, &lossy(key))?;
            let (add, list) = match list.strip_prefix(b"+") {
                Some(rest) => (true, rest),
                None => (false, list.as_slice()),
            };
            if !add {
                self.taboo.clear();
            }
            for word in list
                .split(|b| b.is_ascii_whitespace() || *b == b',')
                .filter(|w| !w.is_empty())
            {
                let star = if key == b"tabooext" { &b"*"[..] } else { b"" };
                self.taboo.push([star, word].concat());
            }
            return Ok(true);
        }
        let rule = match block {
            Some(r) => r,
            None => &mut self.rule,
        };
        if is_script(key) {
            let slot = match key {
                b"firstaction" => &mut rule.scripts.first,
                b"lastaction" => &mut rule.scripts.last,
                b"prerotate" => &mut rule.scripts.before,
                b"postrotate" => &mut rule.scripts.after,
                _ => &mut rule.scripts.remove,
            };
            *slot = Some(
                text.script()
                    .ok_or("prerotate, postrotate or preremove without endscript")?,
            );
            return Ok(true);
        }
        match key {
            b"hourly" => rule.interval = Interval::Hourly,
            b"daily" => rule.interval = Interval::Daily,
            b"monthly" => rule.interval = Interval::Monthly,
            b"yearly" => rule.interval = Interval::Yearly,
            b"weekly" => {
                let day = operand(text);
                rule.interval = match day.as_slice() {
                    b"" => Interval::Weekly(0),
                    [d @ b'0'..=b'7'] => Interval::Weekly(d - b'0'),
                    _ => return Err(format!("bad weekly directive '{}'", lossy(&day))),
                };
            }
            b"size" => rule.interval = Interval::Size(size("size", &value(text, "size")?)?),
            b"minsize" => rule.min = size("minsize", &value(text, "minsize")?)?,
            b"maxsize" => rule.max = Some(size("maxsize", &value(text, "maxsize")?)?),
            b"rotate" => {
                let n = value(text, "rotate count")?;
                rule.keep = if n == b"-1" {
                    None
                } else {
                    Some(count("rotation count", &n)?)
                };
            }
            b"start" => rule.start = count("start count", &value(text, "start count")?)?,
            b"minage" => rule.min_age = count("minimum age", &value(text, "minage count")?)?.into(),
            b"maxage" => {
                rule.max_age = Some(count("maximum age", &value(text, "maxage count")?)?.into())
            }
            b"create" => rule.create = Some(owner(&tokens(&operand(text)), false)?),
            b"nocreate" => rule.create = None,
            b"createolddir" => rule.create_old_dir = Some(owner(&tokens(&operand(text)), true)?),
            b"nocreateolddir" => rule.create_old_dir = None,
            b"copy" => {
                rule.copy = true;
                rule.truncate = false;
                rule.rename_copy = false;
            }
            b"nocopy" | b"nocopytruncate" => {
                rule.copy = false;
                rule.truncate = false;
            }
            b"copytruncate" => {
                rule.copy = true;
                rule.truncate = true;
                rule.rename_copy = false;
            }
            b"renamecopy" => {
                rule.rename_copy = true;
                rule.copy = false;
                rule.truncate = false;
            }
            b"norenamecopy" => rule.rename_copy = false,
            b"ifempty" => rule.empty = true,
            b"notifempty" => rule.empty = false,
            b"missingok" => rule.missing = true,
            b"nomissingok" => rule.missing = false,
            b"allowhardlink" => rule.links = true,
            b"noallowhardlink" => rule.links = false,
            b"ignoreduplicates" => rule.once = true,
            b"sharedscripts" => rule.shared = true,
            b"nosharedscripts" => rule.shared = false,
            b"compress" => rule.compress = true,
            b"nocompress" => rule.compress = false,
            b"delaycompress" => rule.delay = true,
            b"nodelaycompress" => rule.delay = false,
            b"compresscmd" => {
                rule.compress_with = value(text, "compresscmd")?;
                self.report.tell(&format!(
                    "compress_prog is now {}",
                    lossy(&rule.compress_with)
                ));
                let suffix: Option<&[u8]> = match command_name(&rule.compress_with) {
                    b"bzip2" => Some(b".bz2"),
                    b"xz" => Some(b".xz"),
                    b"zstd" => Some(b".zst"),
                    b"lz4" => Some(b".lz4"),
                    _ => None,
                };
                if let Some(s) = suffix {
                    rule.compress_suffix = s.to_vec();
                    self.report
                        .tell(&format!("compress_ext was changed to {}", lossy(s)));
                }
            }
            b"uncompresscmd" => rule.uncompress_with = value(text, "uncompresscmd")?,
            b"compressext" => {
                rule.compress_suffix = suffix(value(text, "compressext")?)?;
                self.report.tell(&format!(
                    "compress_ext is now {}",
                    lossy(&rule.compress_suffix)
                ));
            }
            b"compressoptions" => {
                let options = value(text, "compressoptions")?;
                self.report
                    .tell(&format!("compress_options is now  {}", lossy(&options)));
                rule.compress_options = Some(options);
            }
            b"dateext" => rule.dated = true,
            b"nodateext" => rule.dated = false,
            b"dateyesterday" => {
                rule.yesterday = true;
                rule.hour_ago = false;
            }
            b"datehourago" => {
                rule.hour_ago = true;
                rule.yesterday = false;
            }
            b"dateformat" => rule.date_format = Some(suffix(value(text, "dateformat")?)?),
            b"extension" => rule.extension = Some(suffix(value(text, "extension")?)?),
            b"addextension" => rule.add_extension = Some(suffix(value(text, "addextension")?)?),
            b"olddir" => {
                let dir = value(text, "olddir")?;
                self.report.tell(&format!("olddir is now {}", lossy(&dir)));
                rule.old_dir = Some(dir);
            }
            b"noolddir" => rule.old_dir = None,
            b"mail" => rule.mail = Some(value(text, "mail")?),
            b"nomail" => rule.mail = None,
            b"mailfirst" => rule.mail_first = true,
            b"maillast" => rule.mail_first = false,
            b"shred" => rule.shred = true,
            b"noshred" => rule.shred = false,
            b"shredcycles" => {
                rule.shred_cycles = Some(count("shred cycles", &value(text, "shredcycles")?)?)
            }
            b"su" => {
                let words = value(text, "su")?;
                rule.user = Some(match tokens(&words).as_slice() {
                    [u, g] => (user(u)?, group(g)?),
                    [_] => return Err("no group for su".into()),
                    _ => return Err("extra arguments for su".into()),
                });
            }
            _ => {
                text.rest();
                self.report.warn(&format!(
                    "{}:{line} unknown option '{}' -- ignoring line",
                    name.display(),
                    lossy(key)
                ));
            }
        }
        Ok(true)
    }
}
pub fn command_name(path: &[u8]) -> &[u8] {
    path.rsplit(|b| *b == b'/').next().unwrap_or(path)
}
/// Part of a file name, which cannot lead to another folder.
fn suffix(s: Vec<u8>) -> Outcome<Vec<u8>> {
    if s.contains(&b'/') {
        return Err(format!("'{}' cannot hold a slash", lossy(&s)));
    }
    Ok(s)
}
/// The rest of the line, after an optional equals sign.
fn operand(text: &mut Text<'_>) -> Vec<u8> {
    let rest = text.rest().trim_ascii();
    let rest = rest.strip_prefix(b"=").unwrap_or(rest).trim_ascii();
    let rest = match rest {
        [q @ (b'"' | b'\''), inner @ .., last] if q == last && !inner.contains(q) => inner,
        _ => rest,
    };
    rest.to_vec()
}
fn value(text: &mut Text<'_>, what: &str) -> Outcome<Vec<u8>> {
    let v = operand(text);
    if v.is_empty() || v.contains(&0) {
        return Err(format!("argument expected after {what}"));
    }
    Ok(v)
}
/// `~/` is the folder of the caller.
fn home(path: Vec<u8>) -> Vec<u8> {
    match (path.strip_prefix(b"~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(h)) if !h.is_empty() => [h.as_bytes(), b"/", rest].concat(),
        _ => path,
    }
}
/// The first folder on the way to `path` in which an account other than root and
/// `me` can replace the next name.
fn loose(path: &Path, me: u32) -> io::Result<Option<PathBuf>> {
    use std::path::Component;
    let parts = |path: &Path| -> Vec<OsString> {
        let names = path.components().rev();
        names.map(|c| c.as_os_str().to_owned()).collect()
    };
    let mine = |m: &fs::Metadata| m.uid() == 0 || m.uid() == me;
    let mut left = parts(path);
    let mut here = PathBuf::from("/");
    let mut links = 0;
    while let Some(name) = left.pop() {
        match Path::new(&name).components().next() {
            Some(Component::RootDir) => {
                here = PathBuf::from("/");
                continue;
            }
            Some(Component::ParentDir) => {
                here.pop();
                continue;
            }
            Some(Component::Normal(_)) => (),
            _ => continue,
        }
        let next = here.join(&name);
        let absent = |e: io::Error| match e.kind() {
            io::ErrorKind::NotFound => Ok(None),
            _ => Err(e),
        };
        // Nobody can put anything into a folder that is still to be made.
        let Some(folder) = fs::symlink_metadata(&here).map(Some).or_else(absent)? else {
            return Ok(None);
        };
        let entry = fs::symlink_metadata(&next).map(Some).or_else(absent)?;
        let link = entry.as_ref().is_some_and(|m| m.is_symlink());
        let others = folder.mode() & 0o002 != 0 || folder.mode() & 0o020 != 0 && folder.gid() != 0;
        // In a sticky folder such as /tmp, only the owner can take a name away.
        let sticky = folder.mode() & 0o1000 != 0 && !link && entry.as_ref().is_some_and(mine);
        if !mine(&folder) || others && !sticky {
            return Ok(Some(here));
        }
        if link {
            links += 1;
            if links > 40 {
                return Err(io::Error::other("Too many levels of symbolic links"));
            }
            left.extend(parts(&fs::read_link(&next)?));
        } else {
            here = next;
        }
    }
    Ok(None)
}
#[test]
fn a_loose_folder_on_the_way_is_found() {
    use std::os::unix::fs::symlink;
    let me = bu_sys::user_ids().0;
    let root = std::env::temp_dir().join(format!("loose-{}", std::process::id()));
    fs::create_dir_all(root.join("open/kept")).unwrap();
    fs::create_dir_all(root.join("shut/kept")).unwrap();
    let set = |name: &str, mode| {
        fs::set_permissions(root.join(name), fs::Permissions::from_mode(mode)).unwrap()
    };
    symlink("../open/kept", root.join("shut/link")).unwrap();
    symlink("shut", root.join("alias")).unwrap();
    set("open", 0o777);
    let real = fs::canonicalize(&root).unwrap();
    for (path, bad) in [
        ("shut/kept", false),
        ("shut/new/deep", false),
        ("alias/kept", false),
        ("open", false),
        ("shut/../open", false),
        ("open/kept", true),
        ("open/new", true),
        ("shut/link", true),
        ("alias/link/new", true),
    ] {
        let found = loose(&root.join(path), me).unwrap();
        assert_eq!(found, bad.then(|| real.join("open")), "{path}");
    }
    // Its own folder stays under a sticky one, and a new one could be anybody's.
    set("open", 0o1777);
    assert_eq!(loose(&root.join("open/kept"), me).unwrap(), None);
    assert!(loose(&root.join("open/new"), me).unwrap().is_some());
    fs::remove_dir_all(root).unwrap();
}
fn make(dir: &Path, mode: u32, o: Owner) -> io::Result<()> {
    fs::DirBuilder::new().mode(0o700).create(dir)?;
    let f = File::options()
        .read(true)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::DIRECTORY) as i32)
        .open(dir)?;
    if o.uid.is_some() || o.gid.is_some() {
        std::os::unix::fs::fchown(&f, o.uid, o.gid)?;
    }
    f.set_permissions(fs::Permissions::from_mode(mode))
}
