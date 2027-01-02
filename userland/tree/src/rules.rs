//! Which names a listing leaves out: gitignore(5) files, and the patterns
//! of -P and -I.
use bu_walk::matches_bytes;
use std::{
    borrow::Cow,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// Whether any alternative of any pattern matches. A pattern that ends in a
/// slash is about directories, and an empty alternative matches every name.
pub fn any(patterns: &[Vec<u8>], name: &[u8], directory: bool, fold: bool) -> bool {
    patterns.iter().filter(|p| !p.is_empty()).any(|pattern| {
        pattern.split(|&b| b == b'|').any(|p| {
            let p = match p.strip_suffix(b"/") {
                Some(_) if !directory => return false,
                Some(p) => p,
                None => p,
            };
            p.is_empty() || matches_bytes(p, name, fold)
        })
    })
}

struct Rule {
    show: bool,
    directory: bool,
    /// A pattern with a slash in it is about the whole path from its file.
    anchored: bool,
    /// How many slashes such a path has, where the pattern says so.
    slashes: Option<usize>,
    pattern: Vec<u8>,
}

impl Rule {
    fn parse(line: &[u8]) -> Option<Self> {
        let mut line = line.strip_suffix(b"\r").unwrap_or(line);
        while let Some(rest) = line.strip_suffix(b" ") {
            if rest.ends_with(b"\\") {
                break;
            }
            line = rest;
        }
        if line.starts_with(b"#") {
            return None;
        }
        let show = line.starts_with(b"!");
        let line = &line[usize::from(show)..];
        let directory = line.ends_with(b"/");
        let line = &line[..line.len() - usize::from(directory)];
        let anchored = line.contains(&b'/');
        let line = line.strip_prefix(b"/").unwrap_or(line);
        (!line.is_empty()).then(|| Self {
            show,
            directory,
            anchored,
            slashes: (!line.windows(2).any(|w| w == b"**")).then(|| slashes(line)),
            pattern: line.to_vec(),
        })
    }

    fn matches(&self, path: &[u8], directory: bool, fold: bool) -> bool {
        if self.directory && !directory {
            return false;
        }
        if self.anchored {
            if self.slashes.is_some_and(|n| n != slashes(path)) {
                return false;
            }
            let pattern: Vec<_> = self.pattern.split(|&b| b == b'/').collect();
            let path: Vec<_> = path.split(|&b| b == b'/').collect();
            return whole(&pattern, &path, fold);
        }
        let name = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
        matches_bytes(&self.pattern, name, fold)
    }
}

fn slashes(path: &[u8]) -> usize {
    path.iter().filter(|&&b| b == b'/').count()
}

/// Match component by component. Two stars stand for any number of them,
/// and at the end for at least one.
fn whole(pattern: &[&[u8]], path: &[&[u8]], fold: bool) -> bool {
    match (pattern.split_first(), path.split_first()) {
        (None, None) => true,
        (Some((&b"**", [])), _) => !path.is_empty(),
        (Some((&b"**", rest)), next) => {
            whole(rest, path, fold) || next.is_some_and(|(_, path)| whole(pattern, path, fold))
        }
        (Some((p, rest)), Some((name, path))) => {
            matches_bytes(p, name, fold) && whole(rest, path, fold)
        }
        _ => false,
    }
}

/// The rules of one file, and the files that count for less.
pub struct Rules {
    rules: Vec<Rule>,
    /// What to put before a path from the root of the listing, for a file
    /// above that root.
    above: Vec<u8>,
    /// How much of such a path to leave out, for a file below the root.
    below: usize,
    next: Option<Rc<Rules>>,
}

impl Rules {
    fn read(
        file: &Path,
        above: Vec<u8>,
        below: usize,
        next: Option<Rc<Self>>,
    ) -> io::Result<Option<Rc<Self>>> {
        let text = fs::read(file)?;
        let rules: Vec<_> = text
            .split(|&b| b == b'\n')
            .filter_map(Rule::parse)
            .collect();
        Ok(if rules.is_empty() {
            next
        } else {
            Some(Rc::new(Self {
                rules,
                above,
                below,
                next,
            }))
        })
    }

    /// The files that hold for a root: those named, that of $GIT_DIR, and
    /// the .gitignore of each directory above, up to the top of the work tree.
    pub fn root(root: &Path, named: &[PathBuf]) -> io::Result<Option<Rc<Self>>> {
        let mut rules = None;
        for file in named {
            rules = Self::read(file, Vec::new(), 0, rules)?;
        }
        if let Some(directory) = std::env::var_os("GIT_DIR") {
            let file = Path::new(&directory).join("info/exclude");
            rules = Self::read(&file, Vec::new(), 0, rules.clone()).unwrap_or(rules);
        }
        let Ok(root) = fs::canonicalize(root) else {
            return Ok(rules);
        };
        let top = root.ancestors().position(|p| p.join(".git").exists());
        let depth = top.unwrap_or(root.ancestors().count() - 1);
        for directory in root
            .ancestors()
            .take(depth + 1)
            .skip(1)
            .collect::<Vec<_>>()
            .iter()
            .rev()
        {
            let mut above = root
                .strip_prefix(directory)
                .unwrap_or(&root)
                .as_os_str()
                .as_bytes()
                .to_vec();
            above.push(b'/');
            rules =
                Self::read(&directory.join(".gitignore"), above, 0, rules.clone()).unwrap_or(rules);
        }
        Ok(rules)
    }

    /// The rules inside a directory, whose path from the root is given.
    pub fn enter(directory: &Path, inside: &[u8], outer: &Option<Rc<Self>>) -> Option<Rc<Self>> {
        let below = inside.len() + usize::from(!inside.is_empty());
        Self::read(
            &directory.join(".gitignore"),
            Vec::new(),
            below,
            outer.clone(),
        )
        .unwrap_or_else(|_| outer.clone())
    }

    /// Whether to leave out a path, given from the root of the listing. The
    /// last line that matches decides.
    pub fn hides(&self, path: &[u8], directory: bool, fold: bool) -> bool {
        let mut files = Some(self);
        while let Some(file) = files {
            let below = &path[file.below.min(path.len())..];
            let from_here = match file.above.as_slice() {
                [] => Cow::Borrowed(below),
                above => Cow::Owned([above, below].concat()),
            };
            if let Some(rule) = file
                .rules
                .iter()
                .rev()
                .find(|r| r.matches(&from_here, directory, fold))
            {
                return !rule.show;
            }
            files = file.next.as_deref();
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(line: &str, path: &str, directory: bool) -> bool {
        Rule::parse(line.as_bytes()).is_some_and(|r| r.matches(path.as_bytes(), directory, false))
    }

    #[test]
    fn gitignore_lines() {
        assert!(rule("*.o", "a/b/x.o", false));
        assert!(rule("/x.o", "x.o", false) && !rule("/x.o", "a/x.o", false));
        assert!(rule("b/", "a/b", true) && !rule("b/", "a/b", false));
        assert!(rule("a/**/x", "a/x", false) && rule("a/**/x", "a/b/c/x", false));
        assert!(rule("**/x", "x", false) && rule("**/x", "a/b/x", false));
        assert!(rule("a/**", "a/b/c", false) && !rule("a/**", "a", true));
        assert!(rule("a/*", "a/b", true) && !rule("a/*", "a/b/c", false));
        assert!(rule("x  ", "x", false) && rule("x\\ ", "x ", false));
        assert!(rule("\\#x", "#x", false) && !rule("#x", "#x", false));
        assert!(Rule::parse(b"").is_none() && Rule::parse(b"!").is_none());
    }

    #[test]
    fn alternatives() {
        let patterns = [b"*.c|sub/".to_vec()];
        assert!(any(&patterns, b"a.c", false, false));
        assert!(any(&patterns, b"sub", true, false) && !any(&patterns, b"sub", false, false));
        assert!(any(&[b"A*".to_vec()], b"abc", false, true));
        assert!(any(&[b"x|".to_vec()], b"abc", false, false));
        assert!(!any(&[Vec::new()], b"abc", false, false));
    }
}
