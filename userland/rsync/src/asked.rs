//! What a client has asked the other side for. A name in the lists that does not come from that is refused.
use crate::options::{Names, Options};

/// A name that was asked for, or a pattern of several.
#[derive(Debug, PartialEq)]
struct One {
    parts: Vec<Vec<u8>>,
    /// The folder that the names begin in is told, too.
    top: bool,
}
#[derive(Debug, PartialEq)]
pub struct Asked {
    /// Nothing if it cannot be known here: the other side has the names, or its shell can change them.
    all: Option<Vec<One>>,
    /// The folders on the way to a name come too.
    way: bool,
    /// How far below a folder that was asked for a name can be.
    depth: usize,
}
fn is_wild(part: &[u8]) -> bool {
    part.iter().any(|b| b"*?[".contains(b))
}
impl Asked {
    /// PATHS are those of the command. With --files-from, NAMES are those of the file, if they are known here.
    /// SHELL says that another shell reads the paths.
    pub fn new(o: &Options, paths: &[Vec<u8>], names: Option<&[Vec<u8>]>, shell: bool) -> Self {
        let depth = match () {
            () if o.recursive => usize::MAX,
            () => usize::from(o.dirs.is_some() || o.files_from.is_some()),
        };
        let mut words: Vec<Vec<u8>> = paths.to_vec();
        let mut known = !o.trust && !matches!(o.files_from, Some(Names::There(..)));
        if shell && o.old_args > 0 && o.secluded != Some(true) && o.files_from.is_none() {
            // The other shell reads these. It leaves them as they are if they have nothing but such bytes.
            let plain = |b: &u8| b.is_ascii_alphanumeric() || *b >= 0x80 || b" *?[]/._-+,:@%=".contains(b);
            known &= paths.iter().all(|path| path.iter().all(plain));
            let parts = |path: &Vec<u8>| -> Vec<Vec<u8>> {
                let parts = path.split(|b| *b == b' ').filter(|part| !part.is_empty()).map(<[u8]>::to_vec);
                if path.is_empty() { vec![Vec::new()] } else { parts.collect() }
            };
            words = paths.iter().flat_map(parts).collect();
        }
        if let Some(names) = names {
            words = names.iter().map(|name| crate::source::inside(name)).collect();
        }
        let all = known.then(|| words.iter().map(|word| One::new(word, o.is_relative())).collect());
        Self { all, way: o.is_relative(), depth }
    }
    /// Whether NAME is one of those, or in one of them.
    pub fn has(&self, name: &[u8], folder: bool) -> bool {
        self.all.as_ref().is_none_or(|all| all.iter().any(|one| self.fits(one, name, folder)))
    }
    fn fits(&self, one: &One, name: &[u8], folder: bool) -> bool {
        if name == b"." {
            return one.top || one.parts.is_empty();
        }
        let parts: Vec<&[u8]> = name.split(|b| *b == b'/').collect();
        // Only a pattern stands for other names than itself.
        let same = |(wanted, part): (&Vec<u8>, &&[u8])| wanted == part || is_wild(wanted) && crate::rules::matches(wanted, part);
        std::iter::zip(&one.parts, &parts).all(same)
            && match parts.len().checked_sub(one.parts.len()) {
                Some(below) => below <= self.depth,
                None => self.way && folder,
            }
    }
}
impl One {
    fn new(path: &[u8], relative: bool) -> Self {
        let path = match path.windows(3).position(|three| three == b"/./") {
            Some(at) if relative => &path[at + 3..],
            _ => path,
        };
        let mut parts: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
        if !relative {
            let last = parts.pop().unwrap_or_default();
            // The content of a folder begins at the top. Some shells find `.` and `..` for `.*`.
            let all = matches!(last, b"" | b"." | b"..") || last.starts_with(b".") && is_wild(last) && crate::rules::matches(last, b"..");
            parts = if all { Vec::new() } else { vec![last] };
        }
        parts.retain(|part| !matches!(*part, b"" | b"."));
        Self { parts: parts.into_iter().map(<[u8]>::to_vec).collect(), top: relative && path.starts_with(b"./") }
    }
}

#[cfg(test)]
mod tests {
    use super::Asked;
    use crate::options::Options;

    /// What rsync 3.5.0 takes, too.
    #[test]
    fn only_what_was_asked_for() {
        let names = ["a", "d/b", "e/", "./f", "g/../h"].map(|name| name.as_bytes().to_vec());
        for (line, paths, takes, refuses) in [
            ("-r", "d", "d/ d/x d/x/y", "a x .bashrc dd"),
            ("-r", "d/", "a d/x .ssh/ .", ""),
            ("-r", "*1 d*/e", "a1 d1/e e/ e/x", "a d/ d2/e"),
            ("-r", "{a,b} a\\b", "{a,b} a\\b", "a b ab"),
            ("-r", "x/.*", ". .a a", ""),
            ("-r", ".a*", ".a .ab/c", ". a b"),
            ("-d", "d", "d/ d/x", "d/x/y"),
            ("-rR", "/top/./d/e", "d/ d/e/ d/e/x", ". top/ d d/x x"),
            ("-rR", "*/e", "d/ d/e d/e/x", "d/x x"),
            ("-r --old-args", "a b*", "a b1/x", "c"),
            ("-r --old-args", "a$x", "a c", ""),
            ("-r --old-args", "", ". a", ""),
            ("--files-from=list", "/", ". a d/ d/b/ d/b/x e/x f h", "d/x e/s/y g/h x .bashrc .ssh/ .ssh/k"),
            ("-r --files-from=list", "/", "e/s/y d/b/x/y", "d/x g/h"),
            ("--files-from=:list", "/", "x .bashrc", ""),
        ] {
            let paths: Vec<_> = match line.contains("--old-args") {
                true => vec![paths.as_bytes().to_vec()],
                false => paths.split(' ').map(|path| path.as_bytes().to_vec()).collect(),
            };
            let o = Options::read(line.split(' ').chain(["h:", "x"]).map(|arg| arg.as_bytes().to_vec())).unwrap();
            let names = line.contains("=list").then_some(&names[..]);
            let asked = Asked::new(&o, &paths, names, true);
            for (text, wanted) in [(takes, true), (refuses, false)] {
                for name in text.split(' ').filter(|name| !name.is_empty()) {
                    let bare = name.strip_suffix('/').unwrap_or(name);
                    assert_eq!(asked.has(bare.as_bytes(), bare != name || name == "."), wanted, "{line} {name}");
                }
            }
        }
    }
}
