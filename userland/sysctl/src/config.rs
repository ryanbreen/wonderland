//! sysctl.conf(5) line syntax and sysctl(8) system file precedence.
use super::{diagnostic, Assignment, Settings};
use bu_regex::Regex;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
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
        let Some(value) = parts.next().filter(|_| !key.is_empty()) else {
            diagnostic(&[
                source,
                format!("({number}): invalid syntax, continuing...").as_bytes(),
            ]);
            return None;
        };
        Some(Assignment {
            key: key.to_vec(),
            value: value.trim_ascii().to_vec(),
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

    /// Add what one file asks for to WANTED. False when it can't be opened.
    fn file(&self, path: &Path, wanted: &mut Vec<Assignment>) -> io::Result<bool> {
        if path == Path::new("-") {
            self.lines(path, io::stdin().lock(), wanted)?;
            return Ok(true);
        }
        match fs::File::open(path) {
            Ok(file) => self.lines(path, BufReader::new(file), wanted)?,
            Err(e) => {
                diagnostic(&[
                    b"cannot open \"",
                    path.as_os_str().as_bytes(),
                    b"\": ",
                    bu_diag::file_error(&e).as_bytes(),
                ]);
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn apply(&mut self, wanted: &[Assignment]) -> io::Result<bool> {
        wanted
            .iter()
            .try_fold(true, |ok, assignment| Ok(self.set(assignment)? && ok))
    }

    pub(super) fn load(&mut self, files: &[&OsStr]) -> io::Result<bool> {
        let mut wanted = Vec::new();
        let mut ok = true;
        if files.is_empty() {
            ok = self.file(&self.root.join(LOCAL), &mut wanted)?;
        }
        for file in files {
            for path in expand(Path::new(file))? {
                ok &= self.file(&path, &mut wanted)?;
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
            ok &= self.file(&path, &mut wanted)?;
        }
        Ok(self.apply(&wanted)? && ok)
    }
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
