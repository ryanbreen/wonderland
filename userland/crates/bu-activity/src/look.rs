//! How a report looks: its colors, its dates, and its numbers.
use super::*;

/// What a color of `S_COLORS_SGR` is for.
#[derive(Clone, Copy)]
pub(super) enum Ink {
    /// The name or the number of a processor, a device, or a task.
    Item,
    Number,
    Zero,
    /// From 75%, or up to 25% of what should be free.
    High,
    /// From 90%, or up to 10% of what should be free.
    Highest,
    Restart,
    Comment,
}
/// What a value is, for its color.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Number,
    Percent,
    /// A percentage that is good when it is high.
    Free,
    /// The same, but zero is only zero.
    Merged,
    /// A count, which has no color of its own at zero.
    Count,
}
#[derive(Default)]
pub(super) struct Look {
    codes: Option<[String; 7]>,
    /// ISO 8601 dates.
    pub iso: bool,
}
impl Look {
    pub fn new() -> Self {
        let var = |name| env::var(name).unwrap_or_default();
        let colored = match var("S_COLORS").as_str() {
            "never" => false,
            "always" => true,
            // The tests write to memory.
            _ => !cfg!(test) && io::stdout().is_terminal(),
        };
        Self {
            codes: colored.then(|| Self::codes(&var("S_COLORS_SGR"))),
            iso: var("S_TIME_FORMAT") == "ISO",
        }
    }
    fn codes(list: &str) -> [String; 7] {
        let mut codes =
            ["32;22", "34;1", "34;22", "35;1", "31;1", "31;22", "33;22"].map(String::from);
        for (key, code) in list.split(':').filter_map(|item| item.split_once('=')) {
            let ink = match key {
                "I" => Ink::Item,
                "N" => Ink::Number,
                "Z" => Ink::Zero,
                "W" | "M" => Ink::High,
                "X" | "H" => Ink::Highest,
                "R" => Ink::Restart,
                "C" => Ink::Comment,
                _ => continue,
            };
            if !code.is_empty() && code.bytes().all(|b| b.is_ascii_digit() || b == b';') {
                codes[ink as usize] = code.into();
            }
        }
        codes
    }
    pub fn date(&self, time: u64) -> Result<String> {
        stamp(time, self.form())
    }
    /// The form of a date.
    pub fn form(&self) -> &'static str {
        if self.iso {
            "%Y-%m-%d"
        } else {
            "%m/%d/%y"
        }
    }
    pub fn paint(&self, w: &mut impl Write, ink: Ink, text: &[u8]) -> Result<()> {
        let code = self.codes.as_ref().map_or("", |codes| &codes[ink as usize]);
        self.code(w, code, text)
    }
    /// Text in a color that S_COLORS_SGR does not change.
    pub fn code(&self, w: &mut impl Write, code: &str, text: &[u8]) -> Result<()> {
        if self.codes.is_none() {
            return w.write_all(text);
        }
        write!(w, "\x1b[{code}m")?;
        w.write_all(text)?;
        w.write_all(b"\x1b[0m")
    }
    /// The name of an item, at the right of a column of `width` with a space before it.
    pub fn item(&self, w: &mut impl Write, width: usize, name: &[u8]) -> Result<()> {
        let name = clean(name);
        let mut text = vec![b' '; width.saturating_sub(name.len()).max(1)];
        text.extend(name);
        self.paint(w, Ink::Item, &text)
    }
    /// A value's `text`, in the color for `value`. A unit after it has none.
    pub fn value(&self, w: &mut impl Write, kind: Kind, value: f64, text: &str) -> Result<()> {
        let number = text.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
        // What shows as zero is zero, but a size with a unit has two more decimals than it shows.
        let zero = if text.ends_with(|c: char| c.is_ascii_alphabetic()) {
            value.abs() < 0.005
        } else {
            !text.bytes().any(|b| matches!(b, b'1'..=b'9'))
        };
        let ink = match kind {
            Kind::Percent if value >= 90. => Ink::Highest,
            Kind::Percent if value >= 75. => Ink::High,
            Kind::Count => Ink::Number,
            Kind::Merged | Kind::Number | Kind::Percent if zero => Ink::Zero,
            Kind::Free | Kind::Merged if value <= 10. => Ink::Highest,
            Kind::Free | Kind::Merged if value <= 25. => Ink::High,
            _ => Ink::Number,
        };
        self.paint(w, ink, number.as_bytes())?;
        w.write_all(&text.as_bytes()[number.len()..])
    }
}
