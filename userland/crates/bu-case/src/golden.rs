use std::fmt::Write;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub const MAX_OUTPUT: usize = 1024 * 1024;

pub struct Goldens {
    pub tree: Option<Vec<u8>>,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
    pub status: String,
}

impl Goldens {
    pub fn for_case(suite: &Path, case: &crate::Case) -> Result<Self, String> {
        let mut golden = Self::load(suite, &case.id)?;
        if !case.tree.is_empty() {
            let path = suite.join("golden").join(format!("{}.tree", case.id));
            golden.tree = Some(read_output(&path).map_err(|e| format!("{}: {e}", path.display()))?);
        }
        Ok(golden)
    }

    pub fn compare_tree(&self, case: &crate::Case, root: &Path) -> Result<Option<String>, String> {
        if let Some(expected) = &self.tree {
            let actual = case
                .record_tree(root)
                .map_err(|e| format!("output tree: {e}"))?;
            return Ok((*expected != actual).then(|| diff("tree", expected, &actual)));
        }
        Ok(None)
    }

}

/// Replace each `{version:PACKAGE}` with the version in that package's manifest.
/// Packages sit beside the one that holds the suite, two levels up.
pub fn expand_versions(suite: &Path, text: Vec<u8>) -> Result<Vec<u8>, String> {
    const OPEN: &[u8] = b"{version:";
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_slice();
    while let Some(at) = rest.windows(OPEN.len()).position(|w| w == OPEN) {
        out.extend_from_slice(&rest[..at]);
        let tail = &rest[at + OPEN.len()..];
        let name = tail
            .split(|&b| b == b'}')
            .next()
            .filter(|name| name.len() < tail.len())
            .and_then(|name| std::str::from_utf8(name).ok())
            .filter(|name| crate::package_name(name))
            .ok_or("golden names an invalid package in {version:}")?;
        out.extend_from_slice(package_version(suite, name)?.as_bytes());
        rest = &tail[name.len() + 1..];
    }
    out.extend_from_slice(rest);
    Ok(out)
}

fn package_version(suite: &Path, name: &str) -> Result<String, String> {
    let path = suite.join("../..").join(name).join("Cargo.toml");
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    text.lines()
        .skip_while(|line| line.trim() != "[package]")
        .skip(1)
        .take_while(|line| !line.starts_with('['))
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .map(Into::into)
        .ok_or_else(|| format!("{}: no package version", path.display()))
}

#[test]
fn diagnostic_names() {
    for path in ["/usr/bin/cmp", "/build/cmp"] {
        let raw = format!("cmp: missing operand after '{path}'\n{path}: Try '{path} --help'\nTry 'cmp --help'\ncmp: 'cmp' is a file\n");
        assert_eq!(
            normalize_stderr(raw.as_bytes(), Path::new(path)),
            b"{prog}: missing operand after '{prog}'\n{prog}: Try '{prog} --help'\nTry '{prog} --help'\n{prog}: 'cmp' is a file\n"
        );
    }
    let raw = b"/usr/bin/rm: descend into 'd'? /usr/bin/rm: remove 'd/a'? rm: cannot remove 'd'\n";
    assert_eq!(
        normalize_stderr(raw, Path::new("/usr/bin/rm")),
        b"{prog}: descend into 'd'? {prog}: remove 'd/a'? {prog}: cannot remove 'd'\n"
    );
    let raw = b"runcon: /usr/bin/runcon may be used only on a SELinux kernel\nruncon: /x may be used\n";
    assert_eq!(
        normalize_stderr(raw, Path::new("/usr/bin/runcon")),
        b"{prog}: {prog} may be used only on a SELinux kernel\n{prog}: /x may be used\n"
    );
}
