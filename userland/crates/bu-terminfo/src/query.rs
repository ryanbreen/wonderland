//! What an entry says of one capability, for the commands that use it.
use super::*;

/// A capability, with the value that the terminal gives it.
#[derive(Debug, PartialEq, Eq)]
pub enum Capability<'a> {
    Flag(bool),
    Number(Option<i32>),
    Text(Option<&'a [u8]>),
}

impl Entry {
    /// `None` when neither terminfo(5) nor this entry names it.
    pub fn capability(&self, key: &[u8]) -> Option<Capability<'_>> {
        let kind = match self.caps.get(key) {
            Some(Value::Flag) => return Some(Capability::Flag(true)),
            Some(Value::Number(n)) => return Some(Capability::Number(Some(*n))),
            Some(Value::Text(s)) => return Some(Capability::Text(Some(s))),
            None => find(key)?.kind,
        };
        Some(match kind {
            0 => Capability::Flag(false),
            1 => Capability::Number(None),
            _ => Capability::Text(None),
        })
    }
    pub fn number(&self, key: &str) -> Option<i32> {
        match self.caps.get(key.as_bytes())? {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }
    /// The last of the names, which describes the terminal.
    pub fn description(&self) -> &[u8] {
        self.names.rsplit(|&c| c == b'|').next().unwrap_or_default()
    }
    /// The bytes that clear the screen, and unless `keep` is set, the lines that
    /// scrolled off it, where the terminal says how (`E3`).
    pub fn clear(&self, keep: bool) -> Option<Vec<u8>> {
        let mut out = unpadded(self.text("clear")?);
        if !keep {
            out.extend(self.text("E3").map(unpadded).unwrap_or_default());
        }
        Some(out)
    }
    /// What tset and `tput init` send, or with `reset`, what reset and
    /// `tput reset` do: each reset string, or the initialization string in its
    /// place, then the margins and the file of tab stops. No padding is sent.
    pub fn initialization(&self, reset: bool) -> Vec<u8> {
        let text = |wanted: &str, usual: &str| {
            let text = if reset { self.text(wanted) } else { None };
            text.or_else(|| self.text(usual))
                .map(unpadded)
                .unwrap_or_default()
        };
        let mut out = text("rs1", "is1");
        out.extend(text("rs2", "is2"));
        out.extend(self.text("mgc").map(unpadded).unwrap_or_default());
        let file = |key| self.text(key).filter(|_| reset || key == "if");
        if let Some(name) = file("rf").or_else(|| file("if")) {
            // A database can come without its tab files.
            out.extend(fs::read(OsStr::from_bytes(name)).unwrap_or_default());
        }
        out.extend(text("rs3", "is3"));
        out
    }
}
