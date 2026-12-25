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

    pub(crate) fn has(&self, name: &str) -> bool {
        let kinds = KINDS.iter().zip(self.0);
        kinds.into_iter().any(|((kind, ..), on)| on && *kind == name)
    }
}
