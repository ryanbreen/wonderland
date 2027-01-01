//! The commands that go in front of another one and change how that one runs: Vim's reference
//! manual, :silent, :keepjumps, and the others of their kind.
use super::{
    maps::Side,
    more,
    redirect::{Tee, Written},
    script::THROWN,
    Editor, Input, Result, WRITE,
};
use std::{io::Write, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Modifier {
    /// Without what it says, or with ! without its errors too.
    Silent,
    /// With what it says all the same.
    Unsilent,
    Confirm,
    /// With the option hidden.
    Hide,
    Placed(Side),
    Beside,
    /// In a tab page of its own.
    Paged,
    /// The file that # stands for stays the one that it is.
    KeepAlternate,
    /// No jump and no change is noted.
    KeepJumps,
    /// The last pattern and the search history stay as they are.
    KeepPatterns,
    /// The marks stay in their rows, whatever comes or goes above them.
    LockMarks,
    /// A file whose text it reads has no copy for -r from then on.
    NoCopy,
    /// :set says where an option got its value.
    Verbose,
    /// Only the lines or the names that a pattern matches, or with ! the others.
    Filter,
    /// No command runs by itself for what it does.
    NoEvents,
    /// It changes nothing here: there are no windows of a desktop and no newer script language,
    /// and a filter always leaves the marks in their rows.
    Plain(&'static str),
    Browse,
    /// Nothing that reaches outside of the text.
    Sandbox,
}

/// The lines that a listing shows: those that a pattern matches, or the others.
pub(crate) struct Sieve {
    pattern: super::pattern::Pattern,
    others: bool,
}

/// What goes to the terminal of a command that says nothing: only that a program needs it.
/// The text is for :redir.
struct Hushed<'a>(&'a mut dyn Write, Option<Rc<Written>>);

impl Write for Hushed<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Some(written) = &self.1 {
            written.add(bytes);
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush()
    }
}

/// The pattern of :filter at the start of its arguments: up to the same character, or a word.
pub(crate) fn sieve_pattern<'a>(s: &mut &'a [u8]) -> Option<&'a [u8]> {
    let text = s.trim_ascii_start();
    let (&delim, rest) = text.split_first()?;
    if delim.is_ascii_alphanumeric() || matches!(delim, b'"' | b'|') {
        let end = text.iter().take_while(|b| !b.is_ascii_whitespace());
        let (pattern, rest) = text.split_at(end.count());
        *s = rest;
        return Some(pattern);
    }
    let end = super::pattern::end(rest, delim, true);
    *s = rest.get(end + 1..)?;
    Some(&rest[..end])
}

/// The command that is left of a line without the blanks and the modifiers in front of it.
pub fn unmodified(line: &[u8]) -> &[u8] {
    let mut s = line;
    loop {
        while let [b' ' | b'\t' | b':', rest @ ..] = s {
            s = rest;
        }
        let digits = s.iter().take_while(|b| b.is_ascii_digit()).count();
        let mut rest = &s[digits..];
        let Some((what, _)) = more::command(&mut rest) else {
            return s;
        };
        match what.modifier(rest) {
            Some(Modifier::Verbose) => {}
            Some(_) if digits > 0 => return s,
            Some(Modifier::Filter) => {
                sieve_pattern(&mut rest);
            }
            Some(_) => {}
            None => return s,
        }
        s = rest;
    }
}

/// The modifiers in the order in which <mods> has them. Measured.
const ORDER: [&str; 22] = [
    "browse",
    "confirm",
    "hide",
    "keepalt",
    "keepjumps",
    "keepmarks",
    "keeppatterns",
    "lockmarks",
    "noswapfile",
    "unsilent",
    "noautocmd",
    "silent",
    "legacy",
    "verbose",
    "aboveleft",
    "belowright",
    "botright",
    "topleft",
    "tab",
    "vertical",
    "horizontal",
    "sandbox",
];

impl Modifier {
    /// What <mods> says of it, if anything, and where.
    pub(crate) fn named(self, bang: bool, count: Option<usize>) -> Option<(usize, String)> {
        let name = match self {
            Modifier::Silent => "silent",
            Modifier::Unsilent => "unsilent",
            Modifier::Confirm => "confirm",
            Modifier::Hide => "hide",
            Modifier::Placed(Side::Before) => "aboveleft",
            Modifier::Placed(Side::After) => "belowright",
            Modifier::Placed(Side::First) => "topleft",
            Modifier::Placed(Side::Last) => "botright",
            Modifier::Beside => "vertical",
            Modifier::Paged => "tab",
            Modifier::KeepAlternate => "keepalt",
            Modifier::KeepJumps => "keepjumps",
            Modifier::KeepPatterns => "keeppatterns",
            Modifier::LockMarks => "lockmarks",
            Modifier::NoCopy => "noswapfile",
            Modifier::Verbose => "verbose",
            Modifier::NoEvents => "noautocmd",
            Modifier::Plain(name) => name,
            Modifier::Browse => "browse",
            Modifier::Filter | Modifier::Sandbox | Modifier::Placed(_) => return None,
        };
        let at = ORDER.iter().position(|known| *known == name)?;
        let count = count.map_or(String::new(), |count| count.to_string());
        let bang = if bang && self == Modifier::Silent {
            "!"
        } else {
            ""
        };
        Some((at, format!("{count}{name}{bang}")))
    }
}

impl Editor {
    /// Run something with a modifier in front of it.
    pub(crate) fn with_modifier<T>(
        &mut self,
        named: Option<(usize, String)>,
        run: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let count = self.mods.len();
        self.mods.extend(named);
        let result = run(self);
        self.mods.truncate(count);
        result
    }
    /// The modifiers in front of the command that runs, as <mods> gives them.
    pub(crate) fn modifiers(&self) -> Vec<u8> {
        let mut all: Vec<_> = self.mods.iter().collect();
        // Of two that are the same the one with more to say counts.
        all.sort_by_key(|(at, name)| (*at, std::cmp::Reverse(name.len())));
        all.dedup_by_key(|(at, _)| *at);
        let names: Vec<_> = all.iter().map(|(_, name)| &name[..]).collect();
        names.join(" ").into_bytes()
    }
    /// Whether a listing shows a text.
    pub(crate) fn sifts(&self, text: &[u8]) -> bool {
        self.sieve.as_ref().is_none_or(|sieve| {
            let found = sieve.pattern.find_in(text, 1);
            matches!(found, Ok(Some(_))) != sieve.others
        })
    }

    /// What comes after a command runs, whatever was wrong with that.
    fn after_error<'a>(&mut self, line: &'a [u8], next: &mut Option<&'a [u8]>) {
        if next.is_none() {
            let detail = std::mem::take(&mut self.detail);
            *next = self.rest_of(line);
            self.detail = detail;
        }
    }

    /// Run the command that comes after a modifier. A bar ends both.
    pub(crate) fn modified<'a>(
        &mut self,
        how: Modifier,
        bang: bool,
        rest: &'a [u8],
        next: &mut Option<&'a [u8]>,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        match how {
            Modifier::Plain(_) => self.single_with(rest, next, input, out),
            Modifier::Sandbox => {
                self.sandboxed(rest, |editor| editor.single_with(rest, next, input, out))
            }
            Modifier::NoEvents => {
                let before = std::mem::replace(&mut self.events.none, true);
                let result = self.single_with(rest, next, input, out);
                self.events.none = before;
                result
            }
            Modifier::Silent if self.capturing => {
                let muted = self.muted;
                if bang {
                    self.muted = Some(self.trying);
                }
                let result = self.single_with(rest, next, input, out);
                self.muted = muted;
                match result {
                    Err(error) if bang && (error != THROWN || self.trying == 0) => {
                        self.after_error(rest, next);
                        self.pass_over(error, out)
                    }
                    result => result,
                }
            }
            Modifier::Silent => {
                let whole = self.lists.line.clone();
                self.say_pending(out)?;
                let earlier = std::mem::take(&mut self.note);
                let muted = self.muted;
                if bang {
                    self.muted = Some(self.trying);
                }
                let before = std::mem::replace(&mut self.hushing, true);
                let loud = std::mem::take(&mut self.loud);
                self.hushing = before;
                self.keep_written(false);
                self.hushing = true;
                let written = self.redirect.is_some().then(|| self.written.clone());
                let mut hushed = Hushed(out, written);
                let result = self.single_with(rest, next, input, &mut hushed);
                let _ = self.say_pending(&mut hushed);
                self.muted = muted;
                self.keep_written(false);
                if !self.note.is_empty() {
                    self.keep_message(&self.note.clone().into_bytes());
                }
                // Measured: on a terminal the next command comes right after it.
                self.below &= self.silent();
                self.hushing = before;
                self.note = earlier;
                self.quiet = true;
                let loud = std::mem::replace(&mut self.loud, loud);
                self.hushed = loud.is_empty() && (result.is_ok() || bang);
                let written = self.written.clone();
                let shown = written.again(|| out.write_all(&loud));
                shown.map_err(|_| WRITE)?;
                match result {
                    Err(error)
                        if bang && !self.waits() && (error != THROWN || self.trying == 0) =>
                    {
                        self.after_error(rest, next);
                        if self.detail.is_empty() && super::commands::names_command(error) {
                            self.detail = whole;
                        }
                        self.pass_over(error, out)
                    }
                    result => result,
                }
            }
            Modifier::Unsilent if self.hushing => {
                let mut said = Vec::new();
                self.keep_written(false);
                self.hushing = false;
                let mut tee = Tee(&mut said, self.written.clone());
                let result = self.single_with(rest, next, input, &mut tee);
                let _ = self.say_pending(&mut tee);
                self.keep_written(false);
                self.hushing = true;
                let note = self.take_note();
                if !note.is_empty() {
                    self.keep_message(note.as_bytes());
                    said.extend([note.as_bytes(), b"\n"].concat());
                }
                self.loud.append(&mut said);
                result
            }
            Modifier::Unsilent => self.single_with(rest, next, input, out),
            Modifier::Browse => {
                let before = std::mem::replace(&mut self.browsing, true);
                let result = self.single_with(rest, next, input, out);
                self.browsing = before;
                result
            }
            Modifier::Confirm => {
                let before = std::mem::replace(&mut self.confirming, true);
                let result = self.single_with(rest, next, input, out);
                self.confirming = before;
                result
            }
            Modifier::Hide => {
                let hidden = self.flag("hidden");
                self.set_flag("hidden", true);
                let result = self.single_with(rest, next, input, out);
                self.set_flag("hidden", hidden);
                result
            }
            Modifier::Paged if rest.trim_ascii().is_empty() => Ok(()),
            Modifier::Placed(_) | Modifier::Beside if rest.trim_ascii().is_empty() => {
                Err("Argument required")
            }
            Modifier::Placed(_) | Modifier::Beside | Modifier::Paged => {
                let before = self.shape;
                match how {
                    Modifier::Placed(place) => self.shape.0 = place,
                    Modifier::Paged => self.shape.0 = Side::Page(self.tab.max(1)),
                    _ => self.shape.1 = true,
                }
                let result = self.single_with(rest, next, input, out);
                self.shape = before;
                result
            }
            Modifier::KeepAlternate => {
                let before = self.other;
                let result = self.single_with(rest, next, input, out);
                self.other = before;
                result
            }
            Modifier::KeepJumps => {
                const PLACES: [u8; 3] = *b"'.^";
                let jumps = self.jumps.clone();
                let (file, changes) = (self.number, self.buffer.changes.clone());
                let marks = PLACES.map(|key| self.buffer.mark_of(key));
                let version = self.buffer.revision();
                let edits = self.buffer.edits();
                let result = self.single_with(rest, next, input, out);
                self.jumps = jumps;
                (self.jumped, self.unnoted) = (false, true);
                if file == self.number {
                    self.buffer.changes = changes;
                    for (key, mark) in PLACES.into_iter().zip(marks) {
                        self.buffer.put_mark(key, mark);
                    }
                    // Without a change of its own it is not about the next one.
                    let changed = self.buffer.revision() != version;
                    if changed && edits > self.buffer.noted.0 && !self.waits() {
                        // What the line did before it is still noted.
                        self.buffer.noted.1 = Some(edits);
                    } else {
                        self.buffer.unnoted |= changed || self.waits();
                    }
                }
                result
            }
            Modifier::LockMarks => {
                let (file, rows) = (self.number, self.buffer.mark_rows());
                let (version, worked) = (self.buffer.revision(), self.buffer.worked());
                let result = self.single_with(rest, next, input, out);
                if file == self.number {
                    self.buffer.put_rows(&rows);
                    self.buffer.work_again(worked);
                    // Another change of the same line sets its marks all the same.
                    let changed = self.buffer.revision() != version || self.waits();
                    self.buffer.locked = changed && worked.is_none();
                }
                result
            }
            Modifier::KeepPatterns => {
                let before = (self.last_pattern.clone(), self.last_sub.clone());
                let result = self.single_with(rest, next, input, out);
                (self.last_pattern, self.last_sub) = before;
                self.sought = None;
                result
            }
            Modifier::NoCopy => {
                let before = std::mem::replace(&mut self.uncopied, true);
                let result = self.single_with(rest, next, input, out);
                self.uncopied = before;
                result
            }
            Modifier::Verbose => {
                let before = std::mem::replace(&mut self.tells_more, true);
                let result = self.single_with(rest, next, input, out);
                self.tells_more = before;
                result
            }
            Modifier::Filter => {
                let mut rest = rest;
                let text = sieve_pattern(&mut rest).ok_or("Argument required")?;
                let sieve = Sieve {
                    pattern: self.compile(text, None)?,
                    others: bang,
                };
                let before = self.sieve.replace(sieve);
                let result = self.single_with(rest, next, input, out);
                self.sieve = before;
                result
            }
        }
    }
}
