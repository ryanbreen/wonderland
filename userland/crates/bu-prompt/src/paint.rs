//! The colors in a list of matches: `colored-stats`, for what kind of file
//! each one is, and `colored-completion-prefix`, for the part they share.
use bu_color::Colors;

/// The extension in `LS_COLORS` that sets the color of the shared part.
const PREFIX: &[u8] = b".readline-colored-completion-prefix";

/// The keys of `LS_COLORS` that say with 0 or nothing that their kind of file
/// looks like any other.
const OPTIONAL: [&str; 6] = ["su", "sg", "tw", "ow", "st", "ex"];

pub struct Paint {
    colors: Colors,
    prefix: bool,
    kinds: bool,
}

/// One entry of a list.
pub struct Shown {
    pub text: Vec<u8>,
    /// How many columns it takes, without the mark after it.
    pub width: usize,
    pub marked: bool,
}

impl Paint {
    /// Nothing is painted if both variables are off, or if `LS_COLORS` has a
    /// part that ls(1) does not know either.
    pub fn new(value: &[u8], prefix: bool, kinds: bool) -> Option<Self> {
        if !prefix && !kinds {
            return None;
        }
        let colors = Colors::parse(&String::from_utf8_lossy(value)).ok()?;
        Some(Self {
            colors,
            prefix,
            kinds,
        })
    }

    /// Whether a list needs to know the kinds of the files, and whether that
    /// of a link is the kind of what it names.
    pub fn asks(&self) -> Option<bool> {
        self.kinds.then(|| self.colors.link_target())
    }

    /// A name whose first `shared` bytes all matches have. `kinds` are the
    /// keys that fit the file, the closest one first.
    pub fn name(&self, name: &[u8], shared: usize, kinds: &[&str], file: &[u8]) -> Vec<u8> {
        let shared = if self.prefix { shared } else { 0 };
        let (start, rest) = name.split_at(shared.min(name.len()));
        let mut out = Vec::new();
        if !start.is_empty() {
            // Without the extension this is the color of a plain file.
            let own = self.colors.for_name("fi", PREFIX);
            let own = own.filter(|own| Some(*own) != self.colors.get("fi"));
            self.start(own.or_else(|| self.colors.get("so")), &mut out);
            out.extend(crate::keys::visible(start));
            self.end(&mut out);
        }
        if self.kinds {
            self.start(self.color(kinds, file), &mut out);
        }
        out.extend(crate::keys::visible(rest));
        if self.kinds {
            self.end(&mut out);
        }
        out
    }

    fn color(&self, kinds: &[&str], file: &[u8]) -> Option<&[u8]> {
        kinds.iter().find_map(|&kind| {
            let color = match kind {
                "fi" => self.colors.for_name(kind, file)?,
                _ => self.colors.get(kind)?,
            };
            (shows(color) || !OPTIONAL.contains(&kind)).then_some(color)
        })
    }

    fn put(&self, code: &[u8], out: &mut Vec<u8>) {
        out.extend(self.colors.get("lc").unwrap_or_default());
        out.extend(code);
        out.extend(self.colors.get("rc").unwrap_or_default());
    }

    fn start(&self, color: Option<&[u8]>, out: &mut Vec<u8>) {
        let normal = self.colors.get("no").filter(|color| shows(color));
        if let Some(normal) = normal {
            self.put(normal, out);
        }
        if let Some(color) = color {
            if normal.is_some() {
                self.put(b"", out);
            }
            self.put(color, out);
        }
    }

    /// Back to the plain text, also in the rest of the row.
    fn end(&self, out: &mut Vec<u8>) {
        match self.colors.get("ec") {
            Some(end) => out.extend(end),
            None => self.put(self.colors.get("rs").unwrap_or_default(), out),
        }
        out.extend(self.colors.get("cl").unwrap_or(b"\x1b[K"));
    }
}

fn shows(color: &[u8]) -> bool {
    !matches!(color, b"" | b"0" | b"00")
}
