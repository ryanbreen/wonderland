//! What ex and vi say: the messages of Vim's reference manual (message.txt), with their
//! numbers, as a run of Vim shows them.
use super::{
    buffer::history::{now, Travel},
    buffer::{Buffer, NEWEST},
    colors,
    confirm::{NO_BACKUP, NO_BACKUP_COPY, NO_ROOM_FOR_BACKUP},
    files::Disk,
    script::Thrown,
    without_controls, Editor, Result, Spot, ADDRESS, MODIFIED, NO_MATCH, UNKNOWN, WRITE,
};
use bu_nls::Times;
use bu_time::{Timestamp, Zone};
use std::{ffi::OsStr, io::Write, os::unix::ffi::OsStrExt, path::Path};

/// A file has some of its new text, and not the old one. Its detail says where that is.
pub(crate) const DAMAGED: &str = "The file is damaged";
/// A file could not be written, and how Vim says that after its name.
pub const UNWRITABLE: &str = "Cannot open output file";
pub const CANNOT_OPEN: &[u8] = b" E212: Can't open file for writing";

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
    (super::preview::TWICE, super::preview::TWICE, true),
    (super::script::UNDEFINED, "E121: Undefined variable", true),
    (
        super::script::BAD_EXPRESSION,
        "E15: Invalid expression",
        false,
    ),
    (
        super::script::LOCKED,
        "E46: Cannot change read-only variable",
        true,
    ),
    (super::script::NO_VARIABLE, "E108: No such variable", true),
    (super::script::NO_OPTION, "E113: Unknown option", true),
    (
        super::script::NO_FILE,
        "E168: :finish used outside of a sourced file",
        false,
    ),
    (super::script::OPEN_IF, "E171: Missing :endif", false),
    (
        super::own::NO_CAPITAL,
        "E183: User defined commands must start with an uppercase letter",
        false,
    ),
    (
        super::own::NO_COMMAND,
        "E184: No such user-defined command",
        true,
    ),
    (
        super::own::AMBIGUOUS,
        "E464: Ambiguous use of user-defined command",
        true,
    ),
    (super::own::NO_BANG, "E477: No ! allowed", true),
    (super::session::NO_NUMBER, "E526: Missing number", true),
    (
        super::session::NO_FILES,
        "E528: Must specify a ' value",
        true,
    ),
    (super::events::NO_GROUP, "E367: No such group", true),
    (super::events::NO_KIND, "E216: No such group or event", true),
    (
        super::events::NOT_FOR_ALL,
        "E1155: Cannot define autocommands for ALL events",
        false,
    ),
    (
        super::settings::UNSUPPORTED,
        "E519: Option not supported",
        true,
    ),
    (super::settings::ONE_VALUE, super::settings::ONE_VALUE, true),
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
        super::buffers::FIXED,
        "E1513: Cannot switch buffer. 'winfixbuf' is enabled",
        false,
    ),
    (
        MODIFIED,
        "E37: No write since last change (add ! to override)",
        false,
    ),
    (
        "No write since last change",
        "E37: No write since last change",
        false,
    ),
    (ADDRESS, "E16: Invalid range", true),
    (
        super::errors::NOT_POSITIVE,
        super::errors::NOT_POSITIVE,
        true,
    ),
    (
        super::RESTRICTED,
        "E145: Shell commands and some functionality not allowed in rvim",
        false,
    ),
    ("Backwards range given", "E493: Backwards range given", true),
    (
        "Another window has this text",
        "E444: Cannot close last window",
        false,
    ),
    ("Argument required", "E471: Argument required", true),
    (
        super::settings::UNMODIFIABLE,
        "E21: Cannot make changes, 'modifiable' is off",
        false,
    ),
    (
        super::files::UNWRITTEN,
        "E142: File not written: Writing is disabled by 'write' option",
        false,
    ),
    (
        super::files::APART,
        "E382: Cannot write, 'buftype' option is set",
        false,
    ),
    (
        super::files::NO_WRITER,
        "E676: No matching autocommands for buftype=acwrite buffer",
        false,
    ),
    (super::format::NO_ENCODING, super::format::NO_ENCODING, true),
    (super::status::ILLEGAL, "E539: Illegal character", true),
    (super::status::UNBALANCED, "E542: Unbalanced groups", true),
    (
        super::status::UNCLOSED,
        "E540: Unclosed expression sequence",
        true,
    ),
    (super::comments::NO_COLON, "E524: Missing colon", true),
    (super::comments::EMPTY, "E525: Zero length string", true),
    (
        super::modelines::NOT_HERE,
        "E520: Not allowed in a modeline",
        true,
    ),
    (super::modelines::NOT_RUN, super::modelines::NOT_RUN, true),
    (super::files::IGNORED, "E479: No match", false),
    (
        super::files::UNFIT,
        "E513: Write error, conversion failed (make 'fenc' empty to override)",
        false,
    ),
    ("No range allowed", "E481: No range allowed", true),
    ("Not enough room", "E36: Not enough room", false),
    (
        "Cannot rotate when another window is split",
        "E443: Cannot rotate when another window is split",
        false,
    ),
    (
        "Other window contains changes",
        "E445: Other window contains changes",
        false,
    ),
    (
        "Buffer with this name already exists",
        "E95: Buffer with this name already exists",
        false,
    ),
    (
        "Cannot unload last buffer",
        "E90: Cannot unload last buffer",
        false,
    ),
    (
        "File is loaded in another buffer",
        "E139: File is loaded in another buffer",
        false,
    ),
    ("More than one match", "E93: More than one match for", true),
    (
        "No buffers were deleted",
        "E516: No buffers were deleted",
        false,
    ),
    (
        "No buffers were unloaded",
        "E515: No buffers were unloaded",
        false,
    ),
    (
        "No buffers were wiped out",
        "E517: No buffers were wiped out",
        false,
    ),
    (
        "No file name for buffer",
        "E141: No file name for buffer",
        true,
    ),
    ("No matching buffer", "E94: No matching buffer for", true),
    (
        "No modified buffer found",
        "E84: No modified buffer found",
        false,
    ),
    (
        "No name for #",
        "E194: No alternate file name to substitute for '#'",
        false,
    ),
    (
        "Evaluates to an empty string",
        "E500: Evaluates to an empty string",
        false,
    ),
    (
        "There is no listed buffer",
        "E85: There is no listed buffer",
        false,
    ),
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
    ("Deleted mark", "E20: Mark not set", false),
    ("At the last line", "E501: At end-of-file", false),
    (super::EMPTY, "E749: Empty buffer", false),
    ("Empty \\%[]", "E70: Empty \\%[]", false),
    (
        super::maps::KNOWN_KEYS,
        "E227: Mapping already exists for",
        true,
    ),
    (
        super::maps::GLOBAL_KEYS,
        "E225: Global mapping already exists for",
        true,
    ),
    (
        super::maps::GLOBAL_SHORT,
        "E224: Global abbreviation already exists for",
        true,
    ),
    (
        super::maps::KNOWN_SHORT,
        "E226: Abbreviation already exists for",
        true,
    ),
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
    (super::more::BAD_SORT, "E475: Invalid argument", true),
    (
        super::more::OPEN_SORT,
        "E654: Missing delimiter after search pattern",
        true,
    ),
    ("Invalid time", "E475: Invalid argument", true),
    ("Not an argument", "E475: Invalid argument", true),
    (super::tabs::BAD_NUMBER, "E475: Invalid argument", true),
    (
        "The last tab page stays",
        "E784: Cannot close last tab page",
        false,
    ),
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
    ("Number expected", "E39: Number expected", false),
    (
        "Digraph must be just two characters",
        "E1214: Digraph must be just two characters",
        true,
    ),
    (
        "Escape not allowed in digraph",
        "E104: Escape not allowed in digraph",
        false,
    ),
    ("No such abbreviation", "E24: No such abbreviation", false),
    ("No such mapping", "E31: No such mapping", false),
    (
        "No previous command line",
        "E30: No previous command line",
        false,
    ),
    (
        "Only a search goes after ;",
        "E386: Expected '?' or '/'  after ';'",
        false,
    ),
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
    (
        "No file name under the cursor",
        "E446: No file name under cursor",
        false,
    ),
    (
        "No string under the cursor",
        "E348: No string under cursor",
        false,
    ),
    (
        super::here::NO_FILE,
        "E495: No autocommand file name to substitute for \"<afile>\"",
        false,
    ),
    (
        super::here::NO_MATCH,
        "E497: No autocommand match name to substitute for \"<amatch>\"",
        false,
    ),
    (
        super::here::NO_BUFFER,
        "E496: No autocommand buffer number to substitute for \"<abuf>\"",
        false,
    ),
    (
        "No identifier under the cursor",
        "E349: No identifier under cursor",
        false,
    ),
    ("No inserted text yet", "E29: No inserted text yet", false),
    (
        "Not in the window of command lines",
        "E11: Invalid in command-line window; :q<CR> closes the window",
        false,
    ),
    (
        "The window of command lines is open",
        "E1292: Command-line window is already open",
        false,
    ),
    ("Tag stack empty", "E73: Tag stack empty", false),
    (
        "At bottom of tag stack",
        "E555: At bottom of tag stack",
        false,
    ),
    ("At top of tag stack", "E556: At top of tag stack", false),
    (
        "At the first matching tag",
        "E425: Cannot go before first matching tag",
        false,
    ),
    (
        "At the last matching tag",
        "E428: Cannot go beyond last matching tag",
        false,
    ),
    (
        "Only one matching tag",
        "E427: There is only one matching tag",
        false,
    ),
    (
        "Cannot find tag pattern",
        "E434: Can't find tag pattern",
        false,
    ),
    ("Too many file names", "E77: Too many file names", false),
    (
        "No previous directory",
        "E186: No previous directory",
        false,
    ),
    ("Too many \\(", "E51: Too many \\(", false),
    ("Trailing characters", "E488: Trailing characters", true),
    ("Unmatched \\(", "E54: Unmatched \\(", false),
    ("Unmatched \\)", "E55: Unmatched \\)", false),
    ("Unknown mark", "E78: Unknown mark", false),
    ("Unset mark", "E20: Mark not set", false),
    (colors::NO_GROUP, colors::NO_GROUP, true),
    (colors::NO_NAME, colors::NO_NAME, true),
    (colors::NO_COLOR, colors::NO_COLOR, true),
    (colors::NO_ARGUMENT, colors::NO_ARGUMENT, true),
    (colors::NO_SIGN, colors::NO_SIGN, true),
    (colors::NO_VALUE, colors::NO_VALUE, true),
    (colors::NO_LOOK, colors::NO_LOOK, true),
    (colors::NO_SCHEME, colors::NO_SCHEME, true),
    (colors::NO_PART, colors::NO_PART, true),
    (colors::FEW, colors::FEW, true),
    (colors::MANY, colors::MANY, true),
    (colors::BAD, colors::BAD, true),
    (colors::NO_ID, colors::NO_ID, true),
];

/// When a change was made, in seconds before now, or measured from 100 of them on as the time.
fn when(time: u64) -> String {
    let ago = now().saturating_sub(time);
    if ago >= 100 {
        let zone = Zone::load(std::env::var("TZ").ok().as_deref());
        let time = i64::try_from(time)
            .ok()
            .and_then(|time| Timestamp::new(time, 0).ok());
        if let (Some(time), Ok(zone)) = (time, zone) {
            return zone.format(time, "%H:%M:%S").unwrap_or_default();
        }
    }
    match ago {
        1 => "1 second ago".to_owned(),
        _ => format!("{ago} seconds ago"),
    }
}

/// A time, or that of now, in the form that strftime() has.
pub(crate) fn clock(format: &[u8], time: Option<i64>, names: &Times) -> Vec<u8> {
    let zone = Zone::load(std::env::var("TZ").ok().as_deref());
    let time = time.or(i64::try_from(now()).ok());
    let time = time.and_then(|time| Timestamp::new(time, 0).ok());
    let (Some(time), Ok(zone)) = (time, zone) else {
        return Vec::new();
    };
    // Measured: a conversion that nothing knows stays as it is.
    let mut out = Vec::new();
    let mut rest = format;
    while !rest.is_empty() {
        let count = match rest {
            [b'%', b'E' | b'O', _, ..] => 3,
            [b'%', _, ..] => 2,
            [_, rest @ ..] => 1 + rest.iter().take_while(|b| **b != b'%').count(),
            [] => break,
        };
        let (part, tail) = rest.split_at(count);
        rest = tail;
        // The C library knows no quarters.
        let known = part.len() > 1 && part[0] == b'%' && !part.ends_with(b"q");
        let made = known.then(|| zone.format_in(time, part, names).ok());
        match made.flatten() {
            Some(made) => out.extend(made),
            None => out.extend_from_slice(part),
        }
    }
    out
}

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
        if error == super::buffers::UNSAVED {
            let start = b"E37: No write since last change\n\
                E162: No write since last change for buffer \"";
            return [&start[..], &detail, b"\""].concat();
        }
        if error == DAMAGED {
            return detail;
        }
        if let Some(value) = super::value::wrong_value(error) {
            return [error.as_bytes(), b" ", &value].concat();
        }
        let unkept = match error {
            NO_BACKUP => "E510: Can't make backup file (add ! to write anyway)",
            NO_BACKUP_COPY => "E509: Cannot create backup file (add ! to override)",
            NO_ROOM_FOR_BACKUP => "E506: Can't write to backup file (add ! to override)",
            _ => "",
        };
        if !unkept.is_empty() {
            return [b"\"", &detail[..], b"\" ", unkept.as_bytes()].concat();
        }
        if error == UNWRITABLE {
            return [b"\"", &detail[..], b"\"", CANNOT_OPEN].concat();
        }
        let (text, named) = MESSAGES
            .iter()
            .find(|(own, ..)| *own == error)
            .map_or((error, false), |&(_, text, named)| (text, named));
        let mut text = text.as_bytes().to_vec();
        let detail = &detail[..];
        let letter = self
            .letter
            .take()
            .filter(|_| error == super::status::ILLEGAL);
        if let Some(letter) = letter {
            text.extend([b' ', b'<', letter, b'>']);
        }
        text = match error {
            super::functions::EXISTS => [
                b"E122: Function ",
                detail,
                b" already exists, add ! to replace it",
            ]
            .concat(),
            super::functions::IN_USE | super::functions::STAYS => {
                [&text[..], b" ", detail, b": It is in use"].concat()
            }
            super::script::SAID => detail.to_vec(),
            super::script::BAD_EXPRESSION if !detail.is_empty() => {
                [&text[..], b": \"", detail, b"\""].concat()
            }
            super::script::BAD_INNER => [&text[..], b": \"", detail, b"\""].concat(),
            super::value::CONSTANT if !detail.is_empty() => [&text[..], b" of ", detail].concat(),
            super::script::THROWN => match self.thrown.take() {
                // One that was made from an error is that error again.
                Some(Thrown {
                    text,
                    error: Some(_),
                    ..
                }) => {
                    let start = text.iter().position(|&b| b == b':').map_or(0, |at| at + 1);
                    text[start..].to_vec()
                }
                Some(thrown) => [b"E605: Exception not caught: ", &thrown.text[..]].concat(),
                None => text,
            },
            // The detail has a place of its own in these.
            _ if error.contains("%s") => {
                let (start, end) = error.split_once("%s").unwrap_or((error, ""));
                [start.as_bytes(), detail, end.as_bytes()].concat()
            }
            // What a script lacks is named after the message of that.
            _ if !named && error.ends_with(':') => [&text[..], b" ", detail].concat(),
            "Invalid register" => [b"E354: Invalid register name: '", detail, b"'"].concat(),
            super::files::IS_FOLDER => [b"E17: \"", detail, b"\" is a directory"].concat(),
            super::FOLDER if !detail.is_empty() => [b"\"", detail, b"\" is a directory"].concat(),
            "It exists" => [b"E189: \"", detail, b"\" exists (add ! to override)"].concat(),
            "Cannot open for writing" => {
                [b"E190: Cannot open \"", detail, b"\" for writing"].concat()
            }
            super::NO_COPY => [b"E305: No swap file found for ", detail].concat(),
            "No such argument" => [b"E480: No match: ", detail].concat(),
            "More files" => [b"E173: ", detail].concat(),
            "No such mark" => [b"E283: No marks matching \"", detail, b"\""].concat(),
            "No such buffer" => [b"E86: Buffer ", detail, b" does not exist"].concat(),
            "Undo number not found" => [b"E830: Undo number ", detail, b" not found"].concat(),
            "Buffer not found" => [b"E92: Buffer ", detail, b" not found"].concat(),
            "Buffer not saved" => [
                b"E89: No write since last change for buffer ",
                detail,
                b" (add ! to override)",
            ]
            .concat(),
            "No such file for a tag" => [b"E429: File \"", detail, b"\" does not exist"].concat(),
            "Cannot find the file in path" => {
                [b"E345: Can't find file \"", detail, b"\" in path"].concat()
            }
            "Cannot find the name in path" => {
                [b"E447: Can't find file \"", detail, b"\" in path"].concat()
            }
            "No more such files in path" => {
                [b"E347: No more file \"", detail, b"\" found in path"].concat()
            }
            _ => text,
        };
        if named && !detail.is_empty() {
            // These name a thing, and the others quote what was typed.
            let quiet = matches!(
                error,
                super::maps::KNOWN_KEYS
                    | super::maps::KNOWN_SHORT
                    | super::maps::GLOBAL_KEYS
                    | super::maps::GLOBAL_SHORT
                    | "Cannot open command file"
                    | "Cannot open input file"
                    | "Nothing in the register"
                    | "More than one match"
                    | "No file name for buffer"
                    | "No matching buffer"
                    | colors::NO_LOOK
                    | colors::NO_SCHEME
                    | super::script::LOCKED
            );
            text.extend_from_slice(if quiet { b" " } else { b": " });
            text.extend(detail);
        }
        if !self.ahead.is_empty() {
            // What the command did before it failed.
            text = [std::mem::take(&mut self.ahead).as_bytes(), b"\n", &text].concat();
        }
        let last = text.rsplit(|&b| b == b'\n').next().unwrap_or_default();
        // Measured: that there is nothing to undo is no error.
        let fails = !matches!(error, super::buffer::OLDEST | super::buffer::NEWEST);
        let name: &[u8] = if fails { b"errmsg" } else { b"statusmsg" };
        self.own_variables
            .insert(name.to_vec(), super::value::Value::Text(last.to_vec()));
        text
    }

    /// Undo or redo. A text that lacks some of its file is read-only, also when it comes back,
    /// because saving it would lose that. Vim replaces the file then.
    pub(crate) fn with_losses<T>(&mut self, run: impl FnOnce(&mut Buffer) -> T) -> T {
        let before = self.buffer.lossy;
        let result = run(&mut self.buffer);
        let after = self.buffer.lossy;
        if after && !before {
            self.held_back = !self.options.readonly;
            self.set_flag("readonly", true);
        } else if before && !after && std::mem::take(&mut self.held_back) {
            self.set_flag("readonly", false);
        }
        result
    }
    /// Undo some changes, or redo them, and say what that did.
    pub fn travel(&mut self, steps: isize) -> Result<Spot> {
        let before = self.buffer.len();
        let done = self.with_losses(|buffer| buffer.travel(steps))?;
        self.tell_travel(before, &done);
        Ok(done.place)
    }
    /// Go some states back in the order in which they were made, or on, and say what that
    /// did. Returns where the last change was, if there was one.
    pub fn go_by_states(&mut self, back: bool, count: usize) -> Result<Option<Spot>> {
        self.buffer.settle();
        let (state, made) = (self.buffer.state(), self.buffer.made());
        if back {
            let to = self.buffer.nearest(state.saturating_sub(count), true);
            self.go_to_state(to)
        } else if state == made {
            Err(NEWEST)
        } else {
            let to = state.saturating_add(count).min(made);
            self.go_to_state(self.buffer.nearest(to, false))
        }
    }
    /// Go to a state of the text by its number, and say what that did.
    pub(crate) fn go_to_state(&mut self, state: usize) -> Result<Option<Spot>> {
        let before = self.buffer.len();
        if let Some(done) = self.with_losses(|buffer| buffer.go_to_state(state)) {
            self.tell_travel(before, &done);
            return Ok(Some(done.place));
        }
        let (back, number, time) = self.buffer.beside();
        let side = if back { "before" } else { "after" };
        let when = if number == 0 {
            String::new()
        } else {
            when(time)
        };
        self.note = format!("0 changes; {side} #{number}  {when}");
        Ok(None)
    }
    /// Name another change in what was just said.
    pub(crate) fn name_change(&mut self, number: usize) {
        if let Some((what, _)) = self.note.split_once('#') {
            self.note = format!("{what}#{number}  {}", when(self.buffer.time_of(number)));
        }
    }
    /// :undo with a number, which is that of the last change that stays.
    pub(crate) fn go_to_change(&mut self, number: usize) -> Result<Option<Spot>> {
        let before = self.buffer.len();
        let Some(mut done) = self.with_losses(|buffer| buffer.go_to_state(number)) else {
            return self.go_to_state(number);
        };
        if number > 0 && done.back {
            (_, done.number, done.time) = self.buffer.beside();
            done.back = false;
        }
        self.tell_travel(before, &done);
        Ok(Some(done.place))
    }
    /// The ends of the ways through the history, for :undolist.
    pub(crate) fn list_changes(&mut self, out: &mut dyn Write) -> Result<()> {
        self.buffer.settle();
        let leaves = self.buffer.leaves();
        if leaves.is_empty() {
            self.note = "Nothing to undo".into();
            return Ok(());
        }
        let mut text = "number changes  when               saved\n".to_owned();
        for leaf in leaves {
            let row = format!("{:6} {:7}  {}", leaf.number, leaf.depth, when(leaf.time));
            text += &if leaf.saved == 0 {
                format!("{row}\n")
            } else {
                format!("{row:<33}  {:3}\n", leaf.saved)
            };
        }
        out.write_all(text.as_bytes()).map_err(|_| WRITE)
    }
    fn tell_travel(&mut self, before: usize, done: &Travel) {
        let after = self.buffer.len();
        let what = match (after.abs_diff(before), after > before) {
            (0, _) if done.lines == 1 => "1 change".to_owned(),
            (0, _) => format!("{} changes", done.lines),
            (1, true) => "1 more line".to_owned(),
            (1, false) => "1 line less".to_owned(),
            (n, true) => format!("{n} more lines"),
            (n, false) => format!("{n} fewer lines"),
        };
        let side = if done.back { "before" } else { "after" };
        self.note = format!("{what}; {side} #{}  {}", done.number, when(done.time));
    }

    /// A file's name as messages quote it.
    pub(crate) fn quoted(name: &[u8]) -> String {
        let name = without_controls(name);
        format!("\"{}\"", String::from_utf8_lossy(&name))
    }

    /// Whether shortmess has a letter: a stands for the ones that make a message shorter.
    pub(crate) fn shortens(&self, letter: u8) -> bool {
        let letters = self.value("shortmess");
        letters.contains(&letter) || letters.contains(&b'a') && b"filmnrwx".contains(&letter)
    }

    /// What a message says of a file in brackets, in the words that shortmess has.
    fn worded(&self, flags: &str) -> String {
        let mut flags = flags.to_owned();
        for (letter, brief, long) in [
            (b'i', "[noeol]", "[Incomplete last line]"),
            (b'm', "[+]", "[Modified]"),
            (b'n', "[New]", "[New File]"),
            (b'r', "[RO]", "[readonly]"),
            (b'x', "[dos]", "[dos format]"),
            (b'x', "[mac]", "[mac format]"),
            (b'x', "[unix]", "[unix format]"),
        ] {
            if !self.shortens(letter) {
                flags = flags.replace(brief, long);
            }
        }
        flags
    }

    /// Say what was read from a file, or written to it.
    pub(crate) fn tell_file(&mut self, name: &[u8], flags: &str, size: (usize, usize), done: &str) {
        let (lines, bytes) = size;
        let name = Self::quoted(name);
        let short = |letter| self.shortens(letter);
        if done.is_empty() && short(b'F') {
            // What is said of a file that is opened stays away.
            return;
        }
        let done = match done {
            " read" => "",
            _ if short(b'W') => "",
            " written" if short(b'w') => " [w]",
            " appended" if short(b'w') => " [a]",
            done => done,
        };
        let flags = self.worded(flags);
        let size = match (short(b'l'), lines, bytes) {
            (true, ..) => format!("{lines}L, {bytes}B"),
            (_, 1, 1) => "1 line, 1 byte".to_owned(),
            (_, 1, _) => format!("1 line, {bytes} bytes"),
            (_, _, 1) => format!("{lines} lines, 1 byte"),
            _ => format!("{lines} lines, {bytes} bytes"),
        };
        self.note = format!("{name}{flags} {size}{done}");
    }

    /// Say that a file does not exist yet.
    pub(crate) fn tell_new(&mut self, name: &[u8]) {
        if self.shortens(b'F') {
            return;
        }
        let folder = Path::new(OsStr::from_bytes(name)).parent();
        let folder = folder.filter(|folder| !folder.as_os_str().is_empty());
        let new = match folder.is_some_and(|folder| !folder.exists()) {
            true => "[New DIRECTORY]".to_owned(),
            false => self.worded("[New]"),
        };
        self.note = format!("{} {new}", Self::quoted(name));
    }

    /// The file's name, its size, and where the cursor is in it, as Ctrl-G shows them.
    pub fn describe(&self) -> String {
        let name = if self.name.is_empty() {
            let name = String::from_utf8_lossy(self.called(self.number));
            format!("\"{name}\"")
        } else {
            Self::quoted(&self.name)
        };
        let mut flags = String::new();
        for (on, flag) in [
            (self.buffer.modified(), "[+]"),
            (self.disk == Disk::Foreign, "[Not edited]"),
            (self.disk == Disk::Missing, "[New]"),
            (self.options.readonly, "[RO]"),
        ] {
            flags += if on { flag } else { "" };
        }
        let mut text = name;
        if !flags.is_empty() {
            text = text + " " + &self.worded(&flags);
        }
        text = match self.buffer.len() {
            0 => text + " --No lines in buffer--",
            lines => {
                let s = if lines == 1 { "" } else { "s" };
                let row = self.buffer.current().max(1);
                let part = row * 100 / lines;
                match self.ask && !self.flag("ruler") {
                    // Measured: where no ruler shows the place, this does.
                    true => format!(
                        "{text} line {row} of {lines} --{part}%-- col {}",
                        self.column()
                    ),
                    false => format!("{text} {lines} line{s} --{part}%--"),
                }
            }
        };
        let place = self.argument_place();
        match place.strip_prefix(" (") {
            Some(place) if !self.shortens(b'f') => text + " (file " + place,
            _ => text + &place,
        }
    }
    /// The byte of the cursor's line, and its column if that is another one.
    fn column(&self) -> String {
        let line = self.buffer.line(self.buffer.current()).unwrap_or_default();
        let byte = self.cursor + 1;
        match self
            .plain_columns()
            .column(line, self.cursor.min(line.len()))
            + 1
        {
            _ if line.is_empty() => "0-1".into(),
            column if column == byte => byte.to_string(),
            column => format!("{byte}-{column}"),
        }
    }

    /// Which file of an argument list of several the text is.
    pub fn argument_place(&self) -> String {
        let (at, count) = (self.index + 1, self.arguments.len());
        match self.arguments.get(self.index) == Some(&self.name) {
            _ if count < 2 => String::new(),
            true => format!(" ({at} of {count})"),
            false => format!(" (({at}) of {count})"),
        }
    }

    /// Fail with what the error is about.
    /// Fail for a letter that an option does not take.
    pub(crate) fn blame_letter(&mut self, letter: u8) -> &'static str {
        self.letter = Some(letter);
        super::status::ILLEGAL
    }
    pub fn blame(&mut self, detail: &[u8], error: &'static str) -> &'static str {
        self.detail = detail.trim_ascii().to_vec();
        error
    }
}
