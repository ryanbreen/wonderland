//! The table that `scripts/completions.py` writes. A search in it costs nothing until a word of a
//! command is completed.

const TABLE: &str = include_str!("../table.tsv");

#[derive(Clone, Copy, Debug)]
pub struct Row {
    /// The kinds of the operands, with blanks between them.
    pub operands: &'static str,
    pub options: &'static str,
    /// The kinds of the operands after some of the options, as `-e,-f>file`, with semicolons
    /// between such groups.
    pub after: &'static str,
}

/// An option, and what follows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token {
    pub name: &'static str,
    /// The sign for its value, as in the table, or 0 without one.
    pub mark: u8,
    pub kind: &'static str,
}

impl Token {
    pub fn new(text: &'static str) -> Self {
        // curl has an option that is a colon, and others have a question mark.
        let sign = if text.len() == 2 {
            None
        } else {
            text.find([':', '=', '?'])
        };
        match sign {
            Some(at) => Self {
                name: &text[..at],
                mark: text.as_bytes()[at],
                kind: &text[at + 1..],
            },
            None => Self {
                name: text,
                mark: 0,
                kind: "",
            },
        }
    }
}

/// The place of the first line whose name is not below this one.
fn place(name: &[u8]) -> usize {
    let (mut low, mut high) = (0, TABLE.len());
    while low < high {
        let middle = (low + high) / 2;
        let start = TABLE.as_bytes()[..middle].iter().rposition(|&b| b == b'\n');
        let start = start.map_or(0, |at| at + 1);
        let line = line_at(start);
        if line.0.as_bytes() < name {
            low = start + line.1.len() + 1;
        } else {
            high = start;
        }
    }
    low
}

/// The name of a line, and all of it.
fn line_at(start: usize) -> (&'static str, &'static str) {
    let line = TABLE[start..].split('\n').next().unwrap_or_default();
    (line.split('\t').next().unwrap_or_default(), line)
}

/// The rules of a command.
pub fn row(name: &[u8]) -> Option<Row> {
    let mut name = name;
    // The line of another name stands for this one at most once.
    for _ in 0..2 {
        let (own, line) = line_at(place(name));
        if own.is_empty() || own.as_bytes() != name {
            return None;
        }
        let mut fields = line.split('\t').skip(1);
        let operands = fields.next().unwrap_or_default();
        match operands.strip_prefix('=') {
            Some(other) => name = other.as_bytes(),
            None => {
                return Some(Row {
                    operands,
                    options: fields.next().unwrap_or_default(),
                    after: fields.next().unwrap_or_default(),
                })
            }
        }
    }
    None
}

/// The names of all commands, as they stand in a line.
pub fn commands() -> impl Iterator<Item = &'static str> {
    let names = TABLE.lines().filter_map(|line| line.split('\t').next());
    names.filter(|name| !name.starts_with('@'))
}

/// The words that can come next after the start of a name, which ends with a blank.
pub fn children(start: &[u8]) -> impl Iterator<Item = &'static str> {
    let start = start.to_vec();
    let lines = TABLE[place(&start)..].split('\n');
    let names = lines.map(|line| line.split('\t').next().unwrap_or_default());
    let own = names.map_while(move |name| {
        let rest = name.as_bytes().strip_prefix(&start[..])?;
        name.get(name.len() - rest.len()..)
    });
    own.filter(|name| !name.contains(' '))
}

#[cfg(test)]
mod tests {
    use super::{children, row, Token, TABLE};

    #[test]
    fn each_line_is_found_by_its_name() {
        for line in TABLE.lines() {
            let name = line.split('\t').next().unwrap_or_default();
            assert!(row(name.as_bytes()).is_some(), "{name}");
        }
        for name in ["", "a", "zzz", "ls ", "ip nothing"] {
            assert!(row(name.as_bytes()).is_none(), "{name}");
        }
        assert!(children(b"ip route ").any(|name| name == "add"));
        assert!(children(b"ls ").next().is_none());
    }

    #[test]
    fn an_option_has_a_mark() {
        let of = |text| {
            let token = Token::new(text);
            (token.name, token.mark, token.kind)
        };
        assert_eq!(of("-a"), ("-a", 0, ""));
        assert_eq!(of("--file=dir"), ("--file", b'=', "dir"));
        assert_eq!(of("-:"), ("-:", 0, ""));
        assert_eq!(of("-?"), ("-?", 0, ""));
        assert_eq!(of("-:signal"), ("-", b':', "signal"));
        assert_eq!(of("-e:"), ("-e", b':', ""));
    }
}
