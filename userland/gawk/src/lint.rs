//! What --lint says of a program while it runs.
use super::{
    cli::Lint,
    code::{Builtin, Dest, Source, BINMODE, CONVFMT, FIELDWIDTHS, FPAT, FS, IGNORECASE, OFMT, RS},
    format::Format,
    streams::Kind,
    table::Look,
    value::{float, Array, Value},
    vm::{look, Place, Vm},
    ByteSlice, OsStr, OsStrExt, Res,
};
use Value::*;

/// What is said once at most, however often it is found.
#[derive(Clone, Copy)]
pub(super) enum Once {
    Null,
    Records,
    Widths,
    Pattern,
    Case,
    Binary,
    Length,
    Every,
    Separators,
    Fewer,
    Untyped,
    Ending,
    Symbols,
    Functions,
    /// Six letters for sizes follow.
    Letter,
}

/// A number as %g has it.
fn general(n: f64) -> String {
    let mut out = Vec::new();
    float(&mut out, n, b'g', 6);
    String::from_utf8_lossy(&out).into_owned()
}
/// Whether V has no text of its own.
fn textless(v: &Value) -> bool {
    matches!(v, Num(_) | Big(_) | Bool(_) | Pattern(_))
}
fn numberless(v: &Value) -> bool {
    matches!(v, Pattern(_)) || !v.is_unset() && v.numeric().is_none()
}

/// How it is told that PATH was closed with a STATUS other than 0.
fn failed(kind: Kind, path: &[u8], status: i32) -> String {
    let what = match kind {
        Kind::Coprocess => "two-way pipe",
        kind => kind.name(),
    };
    let path = path.diagnostic();
    format!("failure status ({status}) on {what} close of `{path}': Success")
}
/// Whether FORMAT is one for a number with a fraction, like %.6g.
fn fraction(format: &[u8]) -> bool {
    let format = String::from_utf8_lossy(format);
    let digits = |s: &str| !s.contains(|c: char| !c.is_ascii_digit());
    let sizes = format
        .strip_prefix('%')
        .and_then(|s| s.strip_suffix(['e', 'f', 'g', 'E', 'G']));
    let sizes = sizes.map(|s| s.trim_start_matches(['-', '+', ' ', '0', '#', '\'']));
    let parts = sizes.and_then(|s| s.split_once('.'));
    parts.is_some_and(|(width, precision)| digits(width) && digits(precision))
}

impl Vm {
    pub(super) fn first(&self, what: Once, more: u32) -> bool {
        let bit = 1 << (what as u32 + more);
        let seen = self.noted.get();
        self.noted.set(seen | bit);
        seen & bit == 0
    }
    /// Say once that awk has no such thing, and gawk has.
    pub(super) fn extension(&self, once: Once, what: &str) -> Res<()> {
        // LINT alone does not ask for this.
        let asked = matches!(self.cfg.lint, Lint::On | Lint::Fatal | Lint::Invalid);
        if self.lint && asked && !self.cfg.traditional && self.first(once, 0) {
            self.remark(&format!("{what} is a gawk extension"))?;
        }
        Ok(())
    }
    /// Read PLACE as something that a new value is for, which is no use of an old one.
    pub(super) fn look_at(&mut self, place: &Place) -> Res<()> {
        let lint = std::mem::take(&mut self.lint);
        let read = self.read(place);
        self.lint = lint;
        read.map(|_| ())
    }
    /// The element KEY of ARRAY is about to be made if it is not there, to READ it or not.
    pub(super) fn new_item(&self, array: &Array, key: &Value, read: bool) -> Res<()> {
        let hold;
        let look = look!(self, key, hold);
        if array.borrow().get(look).is_some() {
            return Ok(());
        }
        if read {
            let name = self.describe(&Place::Item(array.clone(), key.clone()));
            self.remark(&format!("reference to uninitialized element `{name}'"))?;
        }
        if matches!(look, Look::Bytes(b"")) {
            let name = self.array_name(array);
            self.remark(&format!("subscript of array `{name}' is null string"))?;
        }
        Ok(())
    }
    /// A field, or their number, is used.
    pub(super) fn fields_used(&self) -> Res<()> {
        if self.ending && self.first(Once::Ending, 0) {
            self.remark("accessing fields from an END rule may not be portable")?;
        }
        Ok(())
    }
    /// V says which field is meant.
    #[cold]
    pub(super) fn field_named(&self, v: &Value) -> Res<()> {
        if numberless(v) {
            self.remark("attempt to field reference from non-numeric value")?;
        }
        Ok(())
    }
    pub(super) fn field_read(&self, i: usize, v: &Value) -> Res<()> {
        if i > 0 {
            self.fields_used()?;
        }
        if matches!(v, Absent) {
            self.remark(&format!("reference to uninitialized field `${i}'"))?;
        }
        Ok(())
    }

    /// Look at the arguments of the function NAME.
    pub(super) fn arguments(&self, name: Builtin, args: &[Value]) -> Res<()> {
        let word = format!("{name:?}").to_lowercase();
        let Some(x) = args.first() else {
            return Ok(());
        };
        let y = args.get(1);
        // Input that looks like a number is one for these.
        let number = |v: &Value| textless(v) || v.is_input() && v.numeric().is_some();
        let two = |lacks: fn(&Value) -> bool, what: &str| {
            for (v, which) in [(Some(x), "first"), (y, "second")] {
                if v.is_some_and(lacks) {
                    self.remark(&format!("{word}: received non-{what} {which} argument"))?;
                }
            }
            Ok(())
        };
        match name {
            Builtin::Length if x.array().is_some() => {
                self.extension(Once::Length, "`length(array)'")
            }
            Builtin::Length | Builtin::System | Builtin::Fflush if textless(x) => {
                self.remark(&format!("{word}: received non-string argument"))
            }
            Builtin::Toupper | Builtin::Tolower if number(x) => {
                self.remark(&format!("{word}: received non-string argument"))
            }
            Builtin::Index => two(textless, "string"),
            Builtin::Substr => self.piece(x, y, args.get(2)),
            Builtin::Int
            | Builtin::Sqrt
            | Builtin::Log
            | Builtin::Exp
            | Builtin::Sin
            | Builtin::Cos
            | Builtin::Srand
            | Builtin::Compl
                if numberless(x) =>
            {
                self.remark(&format!("{word}: received non-numeric argument"))
            }
            Builtin::Atan2 => two(numberless, "numeric"),
            Builtin::Lshift | Builtin::Rshift if self.exact.is_none() => two(numberless, "numeric"),
            Builtin::Lshift | Builtin::Rshift => {
                for (i, v) in args.iter().enumerate() {
                    if !self.whole_argument(&word, i, v)? {
                        break;
                    }
                }
                Ok(())
            }
            // These take the last one first.
            Builtin::And | Builtin::Or | Builtin::Xor => {
                for i in (0..args.len()).rev() {
                    if !self.whole_argument(&word, i, &args[i])? {
                        break;
                    }
                }
                Ok(())
            }
            Builtin::Mktime if textless(x) => self.remark("mktime: received non-string argument"),
            Builtin::Strftime => {
                if textless(x) {
                    self.remark("strftime: received non-string first argument")?;
                }
                if y.is_some_and(numberless) {
                    self.remark("strftime: received non-numeric second argument")?;
                }
                if x.bytes() == Some(b"") {
                    self.remark("strftime: received empty format string")?;
                }
                Ok(())
            }
            _ => Ok(()),
        }?;
        if let (Builtin::Compl, Some(context)) = (name, self.exact) {
            let n = x.exact(context);
            if n.is_finite() && n.has_fraction() && !n.is_negative() {
                let n = general(x.num());
                self.remark(&format!("comp({n}): fractional value will be truncated"))?;
            }
        }
        if self.exact.is_none() {
            self.bits(name, &word, x.num(), y.map_or(0., Value::num))?;
        }
        Ok(())
    }
    /// Look at V, the argument I of the function WORD for bits. A negative one is an error, and
    /// nothing is said after it.
    fn whole_argument(&self, word: &str, i: usize, v: &Value) -> Res<bool> {
        let i = i + 1;
        let Some(context) = self.exact else {
            if numberless(v) {
                self.remark(&format!("{word}: argument {i} is non-numeric"))?;
            }
            return Ok(v.num() >= 0.);
        };
        if numberless(v) {
            self.remark(&format!("{word}: received non-numeric argument #{i}"))?;
        }
        let n = v.exact(context);
        let shown = general(v.num());
        if !n.is_finite() {
            self.remark(&format!(
                "{word}: argument #{i} has invalid value {shown}, using 0"
            ))?;
        } else if n.is_negative() {
            return Ok(false);
        } else if n.has_fraction() {
            self.remark(&format!(
                "{word}: argument #{i} fractional value {shown} will be truncated"
            ))?;
        }
        Ok(true)
    }
    /// Look at the numbers of a function for bits. Negative ones are errors.
    fn bits(&self, name: Builtin, word: &str, x: f64, y: f64) -> Res<()> {
        if x < 0. || y < 0. {
            return Ok(());
        }
        match name {
            Builtin::Compl if x.fract() != 0. => self.remark(&format!(
                "compl({x:.6}): fractional value will be truncated"
            )),
            Builtin::Lshift | Builtin::Rshift => {
                let call = format!("{word}({x:.6}, {y:.6})");
                if x.fract() != 0. || y.fract() != 0. {
                    self.remark(&format!("{call}: fractional values will be truncated"))?;
                }
                if y >= 64. {
                    self.remark(&format!(
                        "{call}: too large shift value will give strange results"
                    ))?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
    /// Look at the arguments of substr().
    fn piece(&self, s: &Value, from: Option<&Value>, take: Option<&Value>) -> Res<()> {
        for (v, which) in [(take, "third"), (from, "second")] {
            if v.is_some_and(numberless) {
                self.remark(&format!("substr: received non-numeric {which} argument"))?;
            }
        }
        if textless(s) {
            self.remark("substr: received non-string first argument")?;
        }
        let from = from.map_or(0., Value::num);
        let take = take.map(Value::num);
        let general = |n: f64| match (n.is_nan(), n.is_sign_negative()) {
            (true, false) => "nan".to_owned(),
            (true, true) => "-nan".to_owned(),
            _ => general(n),
        };
        // No text is longer, and the largest count has this many bits.
        let most = 2f64.powi(usize::BITS as i32);
        if let Some(n) = take {
            let shown = general(n);
            if n.is_nan() || n < 1. {
                // One kind of --lint takes a length of 0 for what was meant.
                let least = match &*self.plain_global(super::code::LINT) {
                    b"invalid" => 0.,
                    _ => 1.,
                };
                if n.is_nan() || n < least {
                    self.remark(&format!("substr: length {shown} is not >= {least}"))?;
                }
                return Ok(());
            }
            if n > most {
                self.remark(&format!(
                    "substr: length {shown} too big for string indexing, truncating to {}",
                    general(most)
                ))?;
            } else if n.fract() != 0. {
                self.remark(&format!(
                    "substr: non-integer length {shown} will be truncated"
                ))?;
            }
        }
        let mut shown = general(from);
        let mut start = from.trunc();
        if from.is_nan() || from < 1. {
            self.remark(&format!("substr: start index {shown} is invalid, using 1"))?;
            (shown, start) = ("1".to_owned(), 1.);
        } else if from.is_finite() && from.fract() != 0. {
            self.remark(&format!(
                "substr: non-integer start index {shown} will be truncated"
            ))?;
        }
        let size = self.count(&self.text(s)?);
        if size == 0 {
            return self.remark("substr: source string is zero length");
        }
        if start > size as f64 {
            return self.remark(&format!(
                "substr: start index {shown} is past end of string"
            ));
        }
        match take {
            Some(n) if n.trunc() > size as f64 + 1. - start => self.remark(&format!(
                "substr: length {} at start index {shown} exceeds length of first argument ({size})",
                general(n)
            )),
            _ => Ok(()),
        }
    }
    pub(super) fn string_first(&self, name: &str, v: &Value) -> Res<()> {
        if textless(v) {
            self.remark(&format!("{name}: received non-string first argument"))?;
        }
        Ok(())
    }
    /// split() was given an empty separator.
    pub(super) fn every(&self) -> Res<()> {
        if self.lint && self.first(Once::Every, 0) {
            self.remark("split: null string for third arg is a non-standard extension")?;
        }
        Ok(())
    }
    /// Look at a time that mktime() is to read.
    pub(super) fn date(&self, s: &str) -> Res<()> {
        let mut parts = s.split_whitespace().skip(1).map(str::parse::<i32>);
        let usual = [1..=12, 1..=31, 0..=23, 0..=59, 0..=60]
            .iter()
            .all(|range| matches!(parts.next(), Some(Ok(n)) if range.contains(&n)));
        if !usual {
            self.remark("mktime: at least one of the values is out of the default range")?;
        }
        Ok(())
    }
    /// Look at what the variable in SLOT was set to.
    pub(super) fn setting(&self, slot: u32) -> Res<()> {
        let text = self.plain_global(slot);
        let name = super::code::SPECIAL[slot as usize];
        let once = match slot {
            FS if text.is_empty() => {
                return self.extension(Once::Null, "null string for `FS'");
            }
            RS if self.count(&text) > 1 => {
                return self.extension(Once::Records, "multicharacter value of `RS'");
            }
            CONVFMT | OFMT if !fraction(&text) => {
                let shown = text.diagnostic();
                return self.remark(&format!("bad `{name}' specification `{shown}'"));
            }
            FIELDWIDTHS => Once::Widths,
            FPAT => Once::Pattern,
            IGNORECASE => Once::Case,
            BINMODE => Once::Binary,
            _ => return Ok(()),
        };
        self.extension(once, &format!("`{name}'"))
    }
    /// PATH, which was open as KIND, was closed with STATUS, and in one DIRECTION or not.
    pub(super) fn closed(
        &self,
        path: &[u8],
        kind: Option<Kind>,
        direction: bool,
        status: i32,
    ) -> Res<()> {
        let shown = path.diagnostic();
        let Some(kind) = kind else {
            return self.remark(&format!(
                "close: `{shown}' is not an open file, pipe or co-process"
            ));
        };
        if direction && kind != Kind::Coprocess {
            self.remark(&format!(
                "close: redirection `{shown}' not opened with `|&', second argument ignored"
            ))?;
        }
        if status > 0 {
            self.remark(&failed(kind, path, status))?;
        }
        Ok(())
    }
    pub(super) fn format_given(&self, format: &Value) -> Res<()> {
        if textless(format) {
            self.remark("printf/sprintf: received non-string format string argument")?;
        }
        Ok(())
    }
    /// Say what FORMAT has that means nothing.
    pub(super) fn format_noted(&self, format: &Format) -> Res<()> {
        for (letter, text) in &format.remarks {
            if letter.is_none_or(|i| self.first(Once::Letter, i)) {
                self.remark(text)?;
            }
        }
        Ok(())
    }

    /// Look at a redirection to the file or the command PATH, which VALUE names.
    pub(super) fn redirected(
        &self,
        value: &Value,
        path: &[u8],
        to: Result<Dest, Source>,
    ) -> Res<()> {
        let (sign, kind) = match to {
            Ok(Dest::Append) => (">>", Kind::Output),
            Ok(Dest::Pipe) => ("|", Kind::PipeOutput),
            Ok(Dest::Coprocess) | Err(Source::Coprocess) => ("|&", Kind::Coprocess),
            Ok(_) => (">", Kind::Output),
            Err(Source::Pipe) => ("|", Kind::PipeInput),
            Err(_) => ("<", Kind::Input),
        };
        if textless(value) {
            self.remark(&format!("expression in `{sign}' redirection is a number"))?;
        }
        let shown = path.diagnostic();
        if matches!(path, b"0" | b"1") {
            self.remark(&format!(
                "filename `{shown}' for `{sign}' redirection may be result of logical expression"
            ))?;
        }
        let append = sign == ">>";

        for other in self.streams.others(kind, path, append) {
            self.remark(&if other == kind {
                format!("unnecessary mixing of `>' and `>>' for file `{shown}'")
            } else {
                let (a, b) = (other.min(kind), other.max(kind));
                let and = match (a, b) {
                    (Kind::Input, Kind::Output) => "and for",
                    _ => "and",
                };
                format!("`{shown}' used for {} {and} {}", a.used(), b.used())
            })?;
        }
        if kind == Kind::Input && !self.streams.is_open(kind, path) {
            self.empty_input(path)?;
        }
        Ok(())
    }
    /// Say that PATH, which is to be read, is a file with nothing in it.
    pub(super) fn empty_input(&self, path: &[u8]) -> Res<()> {
        let info = std::fs::metadata(OsStr::from_bytes(path));
        if info.is_ok_and(|m| m.is_file() && m.len() == 0) {
            self.remark(&format!("data file `{}' is empty", path.diagnostic()))?;
        }
        Ok(())
    }
    /// Close what the program left open, the last first. If it ENDED well, --lint tells of each,
    /// and only a status other than 0 can end it as an error.
    pub(super) fn close_all(&mut self, ended: bool) -> Res<()> {
        let mut result = Ok(());
        while let Some((kind, path, closed)) = self.streams.close_last() {
            if self.lint && ended && result.is_ok() {
                self.streams.settle();
                let place = format!("{}: {}warning:", self.cfg.name(), self.record_place());
                if let Ok((status @ 1.., _)) = closed {
                    let text = failed(kind, &path, status);
                    if self.lint_fatal() {
                        result = Err(text.into());
                        continue;
                    }
                    bu_sys::eprintln!("{place} {text}");
                }
                let (what, path) = (kind.name(), path.diagnostic());
                bu_sys::eprintln!("{place} no explicit close of {what} `{path}' provided");
            }
            let told = match closed {
                Ok((_, Some(lost))) => self.unwritten(lost),
                closed => closed.map(|_| ()),
            };
            result = result.and(told);
        }
        result
    }
    /// Whether an array of SIZE at the start of a loop has as many elements at its end.
    pub(super) fn loop_ended(&self, array: &Array, size: usize) -> Res<()> {
        let now = array.borrow().len();
        if now == size {
            return Ok(());
        }
        let name = self.owner(array);
        let name = name.unwrap_or_else(|| self.array_name(array));
        self.remark(&format!(
            "for loop: array `{name}' changed size from {size} to {now} during loop execution"
        ))
    }
}
