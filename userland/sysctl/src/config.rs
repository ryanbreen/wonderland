//! sysctl.conf(5) line syntax and sysctl(8) system file precedence.
use super::{diagnostic, Assignment, Settings, PROC};
use bu_regex::Regex;
use std::{
    collections::{BTreeMap, HashSet},
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, BufReader},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

// sysctl(8), FILES, in descending directory precedence.
const DIRS: [&str; 5] = [
    "etc/sysctl.d",
    "run/sysctl.d",
    "usr/local/lib/sysctl.d",
    "usr/lib/sysctl.d",
    "lib/sysctl.d",
];
const LOCAL: &str = "etc/sysctl.conf";

impl Settings<'_> {
    /// The setting a line asks for. Comments and blank lines ask for none,
    /// and nor does one that can't be read, which is reported.
    pub(super) fn assignment(
        &self,
        line: &[u8],
        source: &[u8],
        number: usize,
    ) -> Option<Assignment> {
        let line = line.trim_ascii();
        if number != 0 && matches!(line.first(), None | Some(b'#' | b';')) {
            return None;
        }
        let optional = line.starts_with(b"-");
        let line = line.strip_prefix(b"-").unwrap_or(line);
        let mut parts = line.splitn(2, |&c| c == b'=');
        let key = parts.next().unwrap_or_default().trim_ascii();
        let value = parts.next();
        if key.is_empty() || value.is_none() && !(optional && number != 0) {
            diagnostic(&[
                source,
                format!("({number}): invalid syntax, continuing...").as_bytes(),
            ]);
            return None;
        }
        Some(Assignment {
            key: key.to_vec(),
            value: value.map(|value| value.trim_ascii().to_vec()),
            optional,
        })
    }

    fn lines(
        &self,
        path: &Path,
        input: impl BufRead,
        wanted: &mut Vec<Assignment>,
    ) -> io::Result<()> {
        for (i, line) in input.split(b'\n').enumerate() {
            wanted.extend(self.assignment(&line?, path.as_os_str().as_bytes(), i + 1));
        }
        Ok(())
    }

    /// Add what one file asks for to WANTED. False when it can't be read, which
    /// is reported, and stops no other file.
    fn file(&self, path: &Path, wanted: &mut Vec<Assignment>) -> bool {
        let failed = |what: &[u8], e: io::Error| {
            let name = path.as_os_str().as_bytes();
            let why = bu_diag::file_error(&e);
            diagnostic(&[what, b" \"", name, b"\": ", why.as_bytes()]);
        };
        let read = if path == Path::new("-") {
            self.lines(path, io::stdin().lock(), wanted)
        } else {
            match fs::File::open(path) {
                Ok(file) => self.lines(path, BufReader::new(file), wanted),
                Err(e) => {
                    failed(b"cannot open", e);
                    return false;
                }
            }
        };
        read.map_err(|e| failed(b"cannot read", e)).is_ok()
    }

    /// Make the settings of all files. A key with a pattern stands for every
    /// key that matches and that no line names by itself.
    fn apply(&mut self, wanted: &[Assignment]) -> io::Result<bool> {
        // What this kernel has not got is skipped without a word. Without
        // /proc/sys that would be everything.
        if self.system || wanted.iter().any(|wanted| is_pattern(&wanted.key)) {
            if !wanted.is_empty() {
                match fs::read_dir(self.root.join(PROC)).map(|mut names| names.next()) {
                    Ok(Some(_)) => (),
                    Ok(None) => {
                        diagnostic(&[b"/proc/sys has no keys"]);
                        return Ok(false);
                    }
                    Err(e) => {
                        let why = super::reason(&e);
                        diagnostic(&[b"cannot open directory /proc/sys: ", why.as_bytes()]);
                        return Ok(false);
                    }
                }
            }
        }
        let keys = wanted.iter().map(|wanted| super::relative(&wanted.key));
        let named: HashSet<_> = keys.filter(|key| !is_pattern(key)).collect();
        let mut ok = true;
        for wanted in wanted.iter().filter(|wanted| wanted.value.is_some()) {
            let key = super::relative(&wanted.key);
            if !is_pattern(&key) {
                ok &= self.set(wanted)?;
                continue;
            }
            for key in self.matching(&key) {
                if !named.contains(&key) {
                    ok &= self.set(&Assignment {
                        key,
                        ..wanted.clone()
                    })?;
                }
            }
        }
        Ok(ok)
    }

    /// The keys that a pattern matches, part by part as glob(7) describes, in
    /// the order of their names. Without a match there is nothing to set.
    fn matching(&self, pattern: &[u8]) -> Vec<Vec<u8>> {
        let mut found = vec![Vec::new()];
        for part in pattern.split(|&b| b == b'/') {
            let join = |before: &Vec<u8>, name: &[u8]| {
                let slash: &[u8] = if before.is_empty() { b"" } else { b"/" };
                [before, slash, name].concat()
            };
            if !is_pattern(part) {
                found = found.iter().map(|before| join(before, part)).collect();
                continue;
            }
            let Some(re) = glob(part) else {
                return Vec::new();
            };
            let mut next = Vec::new();
            for before in &found {
                let directory = self.root.join(PROC).join(OsStr::from_bytes(before));
                let entries = fs::read_dir(directory).into_iter().flatten().flatten();
                let names = entries.map(|entry| entry.file_name());
                let fits = |name: &OsString| {
                    let name = name.as_bytes();
                    name.starts_with(b".") == part.starts_with(b".")
                        && re.is_match_bytes(name).unwrap_or(false)
                };
                let mut names: Vec<_> = names.filter(fits).collect();
                names.sort();
                next.extend(names.iter().map(|name| join(before, name.as_bytes())));
            }
            found = next;
        }
        found.retain(|key| self.find(key).is_ok());
        found
    }

    pub(super) fn load(&mut self, files: &[&OsStr]) -> io::Result<bool> {
        let mut wanted = Vec::new();
        let mut ok = true;
        if files.is_empty() {
            ok = self.file(&self.root.join(LOCAL), &mut wanted);
        }
        for file in files {
            for path in expand(Path::new(file))? {
                ok &= self.file(&path, &mut wanted);
            }
        }
        Ok(self.apply(&wanted)? && ok)
    }

    pub(super) fn system(&mut self) -> io::Result<bool> {
        // Mask lower-priority copies before sorting by basename.
        let mut selected = BTreeMap::new();
        for dir in DIRS {
            let entries = match fs::read_dir(self.root.join(dir)) {
                Ok(entries) => entries,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                let name = entry.file_name();
                if name.as_bytes().ends_with(b".conf") {
                    selected.entry(name).or_insert_with(|| entry.path());
                }
            }
        }
        let local = self.root.join(LOCAL);
        let mut wanted = Vec::new();
        let mut ok = true;
        for path in selected
            .into_values()
            .chain(local.try_exists()?.then_some(local))
        {
            if !self.quiet {
                self.out.write_all(b"* Applying ")?;
                self.out.write_all(path.as_os_str().as_bytes())?;
                self.out.write_all(b" ...\n")?;
            }
            ok &= self.file(&path, &mut wanted);
        }

        Ok(self.apply(&wanted)? && ok)
    }
}

fn is_pattern(key: &[u8]) -> bool {
    key.iter().any(|b| b"*?[".contains(b))
}

/// One part of a pattern as a regular expression, unless it is malformed.
fn glob(part: &[u8]) -> Option<Regex> {
    let mut pattern = b"^".to_vec();
    let mut rest = part;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match b {
            b'*' => pattern.extend_from_slice(b".*"),
            b'?' => pattern.push(b'.'),
            b'[' => {
                let not = usize::from(matches!(rest.first(), Some(b'!' | b'^')));
                // A bracket right after the start stands for itself.
                let end = rest.iter().skip(not + 1).position(|&b| b == b']')? + not + 1;
                pattern.extend_from_slice(if not == 1 { b"[^" } else { b"[" });
                pattern.extend_from_slice(&rest[not..=end]);
                rest = &rest[end + 1..];
            }
            _ if b.is_ascii_punctuation() && b != b'_' => pattern.extend_from_slice(&[b'\\', b]),
            _ => pattern.push(b),
        }
    }
    pattern.push(b'$');
    Regex::new_bytes(&pattern, Default::default()).ok()
}

// Accept a literal path first. sysctl(8) permits a filename expression,
// and the reference also expands shell-style *.conf operands itself.
fn expand(path: &Path) -> io::Result<Vec<PathBuf>> {
    let literal = || vec![path.to_owned()];
    let Some(name) = path.file_name() else {
        return Ok(literal());
    };
    let name = name.as_bytes();
    if !name.iter().any(|b| b"*?[(^$|+\\".contains(b)) || path.exists() {
        return Ok(literal());
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(_) => return Ok(literal()),
    };
    let mut pattern = b"^(".to_vec();
    if name.iter().any(|b| b"(^$|+\\".contains(b)) || name.windows(2).any(|w| w == b".*") {
        pattern.extend_from_slice(name);
    } else {
        for &b in name {
            match b {
                b'*' => pattern.extend_from_slice(b".*"),
                b'?' => pattern.push(b'.'),
                b'.' => pattern.extend_from_slice(br"\."),
                _ => pattern.push(b),
            }
        }
    }
    pattern.extend_from_slice(b")$");
    let Ok(re) = Regex::new_bytes(&pattern, Default::default()) else {
        return Ok(literal());
    };
    let mut paths = vec![];
    for entry in entries {
        let entry = entry?;
        let file = entry.file_name();
        if !name.starts_with(b".") && file.as_bytes().starts_with(b".") {
            continue;
        }
        if re
            .is_match_bytes(file.as_bytes())
            .map_err(io::Error::other)?
        {
            paths.push(path.with_file_name(file));
        }
    }
    paths.sort();
    if paths.is_empty() {
        return Ok(literal());
    }
    Ok(paths)
}
