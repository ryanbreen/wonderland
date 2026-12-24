//! What ex and vi say: the messages of Vim's reference manual (message.txt), with their
//! numbers, as a run of Vim shows them.
use super::{without_controls, Editor, Result, ADDRESS, MODIFIED, NO_MATCH, UNKNOWN};
use std::time::Duration;

/// An error of the editor, Vim's message for it, and whether what the error is about comes
/// after the message.
const MESSAGES: &[(&str, &str, bool)] = &[
    (UNKNOWN, "E492: Not an editor command", true),
    (
        super::settings::UNKNOWN_OPTION,
        "E518: Unknown option",
        true,
    ),
    (super::settings::INVALID, "E474: Invalid argument", true),
    ("Expected a number", "E521: Number required after =", true),
    (
        "Expected positive number",
        "E487: Argument must be positive",
        true,
    ),
    (NO_MATCH, "E486: Pattern not found", true),
    ("Pattern not found", "E486: Pattern not found", true),
    (
        "Hit the top",
        "E384: Search hit TOP without match for",
        true,
    ),
    (
        "Hit the bottom",
        "E385: Search hit BOTTOM without match for",
        true,
    ),
    (
        MODIFIED,
        "E37: No write since last change (add ! to override)",
        false,
    ),
    (ADDRESS, "E16: Invalid range", false),
    ("Argument required", "E471: Argument required", false),
    (
        "Cannot change directory",
        "E344: Can't find directory",
        true,
    ),
    (
        "Cannot go before first file",
        "E164: Cannot go before first file",
        false,
    ),
    (
        "Cannot go beyond last file",
        "E165: Cannot go beyond last file",
        false,
    ),
    ("Cannot open command file", "E484: Can't open file", true),
    ("Cannot open input file", "E484: Can't open file", true),
    ("Deleted mark", "E19: Mark has invalid line number", false),
    ("Empty \\%[]", "E70: Empty \\%[]", false),
    ("File exists", "E13: File exists (add ! to override)", false),
    (
        super::files::CHANGED,
        "WARNING: The file has been changed since reading it (add ! to override)",
        false,
    ),
    (
        "File is read-only",
        "E45: 'readonly' option is set (add ! to override)",
        false,
    ),
    (
        "Illegal back reference",
        "E65: Illegal back reference",
        false,
    ),
    ("Invalid argument", "E474: Invalid argument", true),
    ("Invalid command suffix", "E488: Trailing characters", true),
    (
        "Invalid destination",
        "E134: Cannot move a range of lines into itself",
        false,
    ),
    ("Missing ] after \\%[", "E69: Missing ] after \\%[", false),
    ("No alternate filename", "E23: No alternate file", false),
    ("Nothing to redo", "Already at newest change", false),
    ("Nothing to undo", "Already at oldest change", false),
    ("No current filename", "E32: No file name", false),
    ("No previous command", "E34: No previous command", false),
    (
        "No previous macro",
        "E748: No previously used register",
        false,
    ),
    (
        "No previous regular expression",
        "E35: No previous regular expression",
        false,
    ),
    (
        "No previous pattern",
        "E35: No previous regular expression",
        false,
    ),
    (
        "No previous substitute regular expression",
        "E33: No previous substitute regular expression",
        false,
    ),
    (
        "No previous substitution",
        "E33: No previous substitute regular expression",
        false,
    ),
    ("No such abbreviation", "E24: No such abbreviation", false),
    ("No such mapping", "E31: No such mapping", false),
    ("Nothing in the register", "E353: Nothing in register", true),
    (
        "Only one file",
        "E163: There is only one file to edit",
        false,
    ),
    (
        "Partial write requires !",
        "E140: Use ! to write partial buffer",
        false,
    ),
    (
        "Positive count required",
        "E939: Positive count required",
        false,
    ),
    (
        "Reverse range in a character class",
        "E944: Reverse range in character class",
        false,
    ),
    (
        "Syntax error in \\{...}",
        "E554: Syntax error in \\{...}",
        false,
    ),
    ("Tag not found", "E426: Tag not found", true),
    ("Too many \\(", "E51: Too many \\(", false),
    ("Trailing characters", "E488: Trailing characters", true),
    ("Undo number not found", "E830: Undo number not found", true),
    ("Unmatched \\(", "E54: Unmatched \\(", false),
    ("Unmatched \\)", "E55: Unmatched \\)", false),
    ("Unset mark", "E20: Mark not set", false),
];

impl Editor {
    /// An error as Vim says it, with the option, the file, or the command that it is about.
    pub fn explain(&mut self, error: &str) -> Vec<u8> {
        let mut detail = std::mem::take(&mut self.detail);
        if matches!(
            error,
            NO_MATCH | "Pattern not found" | "Hit the top" | "Hit the bottom"
        ) {
            detail.clone_from(&self.last_pattern);
        }
        if error == "Cannot open output file" {
            return [b"\"", &detail[..], b"\" E212: Can't open file for writing"].concat();
        }
        let (text, named) = MESSAGES
            .iter()
            .find(|(own, ..)| *own == error)
            .map_or((error, false), |&(_, text, named)| (text, named));
        let mut text = text.as_bytes().to_vec();
        if named && !detail.is_empty() {
            // These name a thing, and the others quote what was typed.
            let quiet = matches!(
                error,
                "Cannot open command file" | "Cannot open input file" | "Nothing in the register"
            );
            text.extend_from_slice(if quiet { b" " } else { b": " });
            text.extend(detail);
        }
        text
    }

    /// Undo some changes, or redo them, and say what that did.
    pub fn travel(&mut self, steps: isize) -> Result<(usize, Option<usize>)> {
        let before = self.buffer.len();
        let done = self.buffer.travel(steps)?;
        let after = self.buffer.len();
        let what = match (after.abs_diff(before), after > before) {
            (0, _) if done.lines == 1 => "1 change".to_owned(),
            (0, _) => format!("{} changes", done.lines),
            (1, true) => "1 more line".to_owned(),
            (1, false) => "1 line less".to_owned(),
            (n, true) => format!("{n} more lines"),
            (n, false) => format!("{n} fewer lines"),
        };
        let side = if steps < 0 { "before" } else { "after" };
        self.tell_travel(&what, side, done.number, done.ago);
        Ok(done.place)
    }
    pub(crate) fn tell_travel(&mut self, what: &str, side: &str, number: usize, ago: Duration) {
        let ago = match ago.as_secs() {
            1 => "1 second ago".to_owned(),
            n => format!("{n} seconds ago"),
        };
        self.note = format!("{what}; {side} #{number}  {ago}");
    }

    /// A file's name as messages quote it.
    fn quoted(name: &[u8]) -> String {
        let name = without_controls(name);
        format!("\"{}\"", String::from_utf8_lossy(&name))
    }

    /// Say what was read from a file, or written to it.
    pub(crate) fn tell_file(&mut self, name: &[u8], flags: &str, size: (usize, usize), done: &str) {
        let (lines, bytes) = size;
        let name = Self::quoted(name);
        self.note = format!("{name}{flags} {lines}L, {bytes}B{done}");
    }

    /// Say that a file does not exist yet.
    pub(crate) fn tell_new(&mut self, name: &[u8]) {
        self.note = format!("{} [New]", Self::quoted(name));
    }

    /// The file's name, its size, and where the cursor is in it, as Ctrl-G shows them.
    pub fn describe(&self) -> String {
        let name = if self.name.is_empty() {
            "\"[No Name]\"".to_owned()
        } else {
            Self::quoted(&self.name)
        };
        let mut text = name;
        for (on, flag) in [
            (self.buffer.modified(), " [Modified]"),
            (self.renamed, " [Not edited]"),
            (self.options.readonly, " [readonly]"),
        ] {
            if on {
                text += flag;
            }
        }
        match self.buffer.len() {
            0 => text + " --No lines in buffer--",
            lines => {
                let s = if lines == 1 { "" } else { "s" };
                let part = self.buffer.current().max(1) * 100 / lines;
                format!("{text} {lines} line{s} --{part}%--")
            }
        }
    }

    /// Fail with what the error is about.
    pub fn blame(&mut self, detail: &[u8], error: &'static str) -> &'static str {
        self.detail = detail.trim_ascii().to_vec();
        error
    }
}
