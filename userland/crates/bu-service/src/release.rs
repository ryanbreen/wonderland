//! os-release(5): which system this is.
use std::fs;

/// The variables of /etc/os-release, or of /usr/lib/os-release if there is no such file.
#[derive(Default)]
pub struct Release(pub Vec<(String, String)>);

impl Release {
    pub fn read() -> Self {
        let files = ["/etc/os-release", "/usr/lib/os-release"];
        files
            .iter()
            .find_map(|path| fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::parse(&text))
    }

    pub fn parse(text: &str) -> Self {
        let lines = text
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| line.split_once('='));
        Self(
            lines
                .map(|(name, value)| (name.into(), unquoted(value.trim())))
                .collect(),
        )
    }

    /// The value of a variable, or an empty one.
    pub fn get(&self, name: &str) -> &str {
        self.0
            .iter()
            .rev()
            .find(|(known, _)| known == name)
            .map_or("", |(_, value)| value)
    }
}

/// A value without the quotes and the backslashes that a shell takes away.
fn unquoted(value: &str) -> String {
    if let Some(plain) = value
        .strip_prefix('\'')
        .and_then(|value| value.strip_suffix('\''))
    {
        return plain.into();
    }
    let value = value
        .strip_prefix('"')
        .and_then(|value| value.strip_suffix('"'))
        .unwrap_or(value);
    let mut plain = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        plain.push(if c == '\\' {
            chars.next().unwrap_or(c)
        } else {
            c
        });
    }
    plain
}

#[test]
fn values_lose_their_quotes() {
    let release =
        Release::parse("# X=1\nID=debian\nA=\"a \\\"b\\\" \\$c \\\\ d\"\nB='x \\y'\nID=x\n");
    assert_eq!(release.get("A"), "a \"b\" $c \\ d");
    assert_eq!(release.get("B"), "x \\y");
    assert_eq!((release.get("ID"), release.get("X")), ("x", ""));
}
