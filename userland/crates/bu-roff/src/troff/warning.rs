//! The kinds of warnings, which the options -w and -W choose from.

/// Each kind, whether it is on by default, and whether `all` has it.
const KINDS: [(&str, bool, bool); 22] = [
    ("break", true, true),
    ("char", true, true),
    ("color", false, true),
    ("delim", true, true),
    ("di", false, false),
    ("el", false, true),
    ("escape", true, true),
    ("file", true, true),
    ("font", true, true),
    ("ig", false, true),
    ("input", false, true),
    ("mac", false, false),
    ("missing", false, true),
    ("number", true, true),
    ("range", false, true),
    ("reg", false, false),
    ("right-brace", false, true),
    ("scale", true, true),
    ("space", true, true),
    ("syntax", false, true),
    ("tab", false, true),
    ("w", false, false),
];

/// What each kind counts for in `.warn` (groff(7), "Warnings").
fn value_of(name: &str) -> i64 {
    const NAMES: [&str; 21] = [
        "char",
        "number",
        "break",
        "delim",
        "el",
        "scale",
        "range",
        "syntax",
        "di",
        "mac",
        "reg",
        "tab",
        "right-brace",
        "missing",
        "input",
        "escape",
        "space",
        "font",
        "ig",
        "color",
        "file",
    ];
    NAMES
        .iter()
        .position(|n| *n == name)
        .map_or(0, |at| 1 << at)
}

/// The kinds of warnings that are on.
#[derive(Clone, Debug)]
pub struct Warnings([bool; KINDS.len()]);

impl Default for Warnings {
    fn default() -> Self {
        Self(KINDS.map(|(_, on, _)| on))
    }
}

impl Warnings {
    /// Turn a kind on or off, or `all` that are no matter of style, or every
    /// one with `w`. False when there is no such kind.
    pub fn choose(&mut self, name: &str, on: bool) -> bool {
        let mut known = name == "all";
        for ((kind, _, in_all), state) in KINDS.iter().zip(&mut self.0) {
            known |= *kind == name;
            if *kind == name || name == "w" || name == "all" && *in_all {
                *state = on;
            }
        }
        known
    }

    /// The kinds as the numbers that `.warn` and its register add up.
    pub(crate) fn number(&self) -> i64 {
        // These are on as errors, which the number does not have.
        let usual = |name| matches!(name, "delim" | "escape" | "scale");
        let all = self.has("range");
        let kinds = KINDS.iter().zip(self.0).filter(|(_, on)| *on);
        let names = kinds.map(|((name, ..), _)| *name);
        names.filter(|name| all || !usual(name)).map(value_of).sum()
    }

    pub(crate) fn set_number(&mut self, number: i64) {
        for ((name, ..), state) in KINDS.iter().zip(&mut self.0) {
            *state = number & value_of(name) != 0;
        }
    }

    pub(crate) fn has(&self, name: &str) -> bool {
        let kinds = KINDS.iter().zip(self.0);
        kinds
            .into_iter()
            .any(|((kind, ..), on)| on && *kind == name)
    }
}
