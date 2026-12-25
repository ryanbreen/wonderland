//! The variables for the server (RFC 1572). Only what the user exports goes there with its
//! value.
use std::{collections::HashSet, ffi::OsString, os::unix::ffi::OsStringExt};

const VAR: u8 = 0;
const VALUE: u8 = 1;
const ESCAPE: u8 = 2;
const USER_VARIABLE: u8 = 3;
/// Those of RFC 1572, section 3.
const KNOWN: [&[u8]; 6] = [
    b"USER",
    b"JOB",
    b"ACCT",
    b"PRINTER",
    b"SYSTEMTYPE",
    b"DISPLAY",
];

#[derive(Clone)]
pub struct Variable {
    pub name: Vec<u8>,
    pub value: Vec<u8>,
    pub export: bool,
}
/// The name alone tells the kind, whether the variable exists or not.
fn kind(name: &[u8]) -> u8 {
    if KNOWN.contains(&name) {
        VAR
    } else {
        USER_VARIABLE
    }
}

/// The newest one is first.
#[derive(Clone)]
pub struct Environ(pub Vec<Variable>);
impl Environ {
    pub fn new(variables: impl Iterator<Item = (OsString, OsString)>, host: &[u8]) -> Self {
        let mut list: Vec<_> = variables
            .map(|(name, value)| Variable {
                name: name.into_vec(),
                value: value.into_vec(),
                export: false,
            })
            .collect();
        list.reverse();
        for variable in &mut list {
            variable.export = matches!(&variable.name[..], b"DISPLAY" | b"PRINTER");
            // The server needs the name of this machine with it.
            if variable.name == b"DISPLAY" {
                let value = &variable.value;
                let local = value.strip_prefix(b"unix").unwrap_or(value);
                if local.starts_with(b":") {
                    variable.value = [host, local].concat();
                }
            }
        }
        Self(list)
    }
    pub fn find(&mut self, name: &[u8]) -> Option<&mut Variable> {
        self.0.iter_mut().find(|variable| variable.name == name)
    }
    pub fn value(&self, name: &[u8]) -> Option<&[u8]> {
        let found = self.0.iter().find(|variable| variable.name == name)?;
        Some(&found.value)
    }
    /// Set a variable, and export it.
    pub fn define(&mut self, name: &[u8], value: &[u8]) {
        match self.find(name) {
            Some(variable) => {
                variable.value = value.to_vec();
                variable.export = true;
            }
            None => self.0.insert(
                0,
                Variable {
                    name: name.to_vec(),
                    value: value.to_vec(),
                    export: true,
                },
            ),
        }
    }
    /// A variable in the words of the protocol. One that is not exported goes without its
    /// value, as one that does not exist.
    pub fn packed(&self, name: &[u8]) -> Vec<u8> {
        let mut text = vec![kind(name)];
        escape(name, &mut text);
        let known = self.0.iter().find(|variable| variable.name == name);
        if let Some(variable) = known.filter(|variable| variable.export) {
            text.push(VALUE);
            escape(&variable.value, &mut text);
        }
        text
    }
    /// The answer to a server that asks for those in REQUEST, or for all. A name counts once,
    /// so the answer cannot be much longer than both the request and the variables.
    pub fn answer(&self, request: &[u8]) -> Vec<u8> {
        let mut text = Vec::new();
        let mut seen = HashSet::new();
        let wanted = names(request);
        // Either kind without a name stands for all of them, as the user may have a name of one
        // kind where the server knows it as the other.
        if request.is_empty() || wanted.iter().any(|name| name.is_empty()) {
            let mut all: Vec<_> = self.0.iter().filter(|variable| variable.export).collect();
            all.sort_by_key(|variable| std::cmp::Reverse(kind(&variable.name)));
            for variable in all {
                text.extend(self.packed(&variable.name));
                seen.insert(&variable.name);
            }
        }
        for name in wanted.iter().filter(|name| !name.is_empty()) {
            if seen.insert(name) {
                text.extend(self.packed(name));
            }
        }
        text
    }
}

fn escape(from: &[u8], to: &mut Vec<u8>) {
    for &byte in from {
        if byte <= USER_VARIABLE {
            to.push(ESCAPE);
        }
        to.push(byte);
    }
}

/// The names in a list of variables. Values are skipped.
fn names(list: &[u8]) -> Vec<Vec<u8>> {
    let mut found: Vec<Vec<u8>> = Vec::new();
    let mut open = false;
    let mut bytes = list.iter().copied();
    while let Some(byte) = bytes.next() {
        let byte = match byte {
            VAR | USER_VARIABLE => {
                found.push(Vec::new());
                open = true;
                continue;
            }
            VALUE => {
                open = false;
                continue;
            }
            ESCAPE => match bytes.next() {
                Some(byte) => byte,
                None => break,
            },
            byte => byte,
        };
        if let Some(name) = found.last_mut().filter(|_| open) {
            name.push(byte);
        }
    }
    found
}

/// A list of variables in words, for the trace.
pub fn describe(list: &[u8]) -> String {
    let mut text = String::new();
    let mut quoted = false;
    let mut bytes = list.iter().copied();
    while let Some(byte) = bytes.next() {
        let word = match byte {
            VAR => "VAR",
            VALUE => "VALUE",
            USER_VARIABLE => "USERVAR",
            _ => {
                let byte = match byte {
                    ESCAPE => bytes.next().unwrap_or(byte),
                    byte => byte,
                };
                if !quoted {
                    text += " \"";
                    quoted = true;
                }
                text += &crate::trace::printable(&[byte]);
                continue;
            }
        };
        if quoted {
            text += "\"";
            quoted = false;
        }
        text += " ";
        text += word;
    }
    if quoted {
        text += "\"";
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Environ {
        let pairs = [
            ("PATH", "/bin"),
            ("DISPLAY", "unix:1"),
            ("A", "x\u{1}y"),
            ("SECRET", "s"),
        ];
        let mut variables =
            Environ::new(pairs.map(|(n, v)| (n.into(), v.into())).into_iter(), b"h");
        variables.find(b"A").unwrap().export = true;
        variables
    }

    #[test]
    fn a_server_gets_values_of_exported_variables_only() {
        let variables = sample();
        let all = b"\x03A\x01x\x02\x01y\0DISPLAY\x01h:1";
        assert_eq!(variables.answer(b""), all);
        assert_eq!(variables.answer(b"\x03SECRET\0PATH"), b"\x03SECRET\x03PATH");
        // One that does not exist looks the same, and a name counts once.
        assert_eq!(variables.answer(b"\0NONE\0NONE\0NONE"), b"\x03NONE");
        assert_eq!(
            variables.answer(b"\0A\x03NONE"),
            b"\x03A\x01x\x02\x01y\x03NONE"
        );
        assert_eq!(variables.answer(b"\0"), all);
        assert_eq!(variables.answer(b"\0\x03\0A"), all);
        assert_eq!(variables.answer(b"\x09"), b"");
        assert_eq!(variables.answer(b"\x02"), b"");
    }

    #[test]
    fn new_variables_come_first_and_old_ones_stay() {
        let mut variables = sample();
        variables.define(b"NEW", b"1");
        variables.define(b"PATH", b"2");
        let names: Vec<_> = variables.0.iter().map(|v| &v.name[..]).collect();
        assert_eq!(names, [&b"NEW"[..], b"SECRET", b"A", b"DISPLAY", b"PATH"]);
        assert!(variables.find(b"PATH").unwrap().export);
        assert_eq!(
            describe(b"\0USER\x01b\x02\x01"),
            " VAR \"USER\" VALUE \"b\\1\""
        );
    }
}
