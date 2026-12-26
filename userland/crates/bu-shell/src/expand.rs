//! Word expansions, POSIX.1-2024 XCU 2.6. Each byte of a word remembers
//! whether it was quoted and whether fields split there.
use crate::{
    arith,
    ast::*,
    braces,
    condition::MATCHES,
    input::{Host, Input},
    operations,
    parser::{is_name, Dialect, Parser},
    pattern::{self, Charset, Paths, Pattern, Quick, Ranges, Rules},
    prompt::unprotected,
    quote,
    shell::{Flow, Opt, Shell, Value, Variable},
    toggles::Toggle,
    variables::Own,
    variables::{split_reference, Key, BAD_SUBSCRIPT},
};
use bu_bytes::ByteSlice;
use std::{borrow::Cow, ops::Range, rc::Rc};

/// The byte is literal in a pattern.
pub const QUOTED: u8 = 1;
/// The byte came from an unquoted expansion, so it can separate fields.
const SPLIT: u8 = 2;
/// Not a byte of the result, but a quoted empty string, which keeps its field.
const EMPTY: u8 = 4;

#[derive(Clone, Default)]
pub struct Text {
    bytes: Bytes,
    flags: Vec<u8>,
}

impl Text {
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn flags(&self) -> &[u8] {
        &self.flags
    }
    pub fn is_quoted(&self, index: usize) -> bool {
        self.flags[index] & QUOTED != 0
    }
    /// Whether one of these bytes is there without a quote.
    pub fn is_special(&self, special: &[u8]) -> bool {
        let mut bytes = self.bytes.iter().zip(&self.flags);
        bytes.any(|(b, flags)| flags & QUOTED == 0 && special.contains(b))
    }
    /// Add text, which has no meaning in a pattern if it is `quoted`.
    pub fn add(&mut self, bytes: &[u8], quoted: bool) {
        self.extend(bytes, if quoted { QUOTED } else { 0 });
    }
    /// A pattern in which only a backslash quotes.
    pub fn pattern(text: &[u8]) -> Self {
        let mut own = Self::default();
        let mut quoted = false;
        for &b in text {
            if !quoted && b == b'\\' {
                quoted = true;
            } else {
                own.add(&[b], std::mem::take(&mut quoted));
            }
        }
        own
    }
    fn push(&mut self, byte: u8, flags: u8) {
        self.bytes.push(byte);
        self.flags.push(flags);
    }
    fn extend(&mut self, bytes: &[u8], flags: u8) {
        self.bytes.extend_from_slice(bytes);
        self.flags.resize(self.bytes.len(), flags);
    }
    fn mark_empty(&mut self) {
        self.push(0, EMPTY);
    }
    /// Quote removal.
    fn without_marks(mut self) -> Self {
        if self.flags.contains(&EMPTY) {
            let mut flags = self.flags.iter();
            self.bytes.retain(|_| flags.next() != Some(&EMPTY));
            self.flags.retain(|&f| f != EMPTY);
        }
        self
    }
    pub fn range(&self, range: Range<usize>) -> Self {
        Self {
            bytes: self.bytes[range.clone()].to_vec(),
            flags: self.flags[range].to_vec(),
        }
    }
}

/// What a word is for.
#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// It makes any number of fields.
    Fields,
    /// It stays one field, as after `case`, in `[[ ]]`, and in a pattern.
    Single,
    /// The value of an assignment, a here-string, or an expression.
    Value,
    HereDocument,
}

/// The fields of one word so far.
struct Output {
    fields: Vec<Text>,
    text: Text,
    role: Role,
}

impl Output {
    fn new(role: Role) -> Self {
        Self {
            fields: Vec::new(),
            text: Text::default(),
            role,
        }
    }
    fn splits(&self) -> bool {
        self.role == Role::Fields
    }
    fn next_field(&mut self) {
        self.fields.push(std::mem::take(&mut self.text));
    }
}

/// The characters of `IFS`.
struct Separators {
    blank: Bytes,
    other: Vec<Bytes>,
    /// Whether each byte can start a separator.
    starts: [bool; 256],
    charset: Charset,
}

impl Separators {
    fn new(ifs: Option<&[u8]>, charset: impl Fn() -> Charset) -> Self {
        let ifs = ifs.unwrap_or(b" \t\n");
        let charset = if ifs.is_ascii() {
            Charset::Bytes
        } else {
            charset()
        };
        let mut own = Self {
            blank: Vec::new(),
            other: Vec::new(),
            starts: [false; 256],
            charset,
        };
        for (start, unit) in charset.unit_indices(ifs) {
            let text = &ifs[start..start + unit.width()];
            own.starts[usize::from(text[0])] = true;
            match text {
                [b @ (b' ' | b'\t' | b'\n')] => own.blank.push(*b),
                _ => own.other.push(text.to_vec()),
            }
        }
        own
    }
    fn is_blank(&self, text: &Text, i: usize) -> bool {
        text.flags.get(i) == Some(&SPLIT) && self.blank.contains(&text.bytes[i])
    }
    /// The length of the separator here that is not white space.
    fn other(&self, text: &Text, i: usize) -> Option<usize> {
        // Quoted bytes cannot complete a separator.
        let found = self.other.iter().find(|s| {
            let flags = text.flags[i..].iter().take(s.len());
            text.bytes[i..].starts_with(s) && flags.into_iter().all(|&f| f == SPLIT)
        })?;
        // A lone byte in IFS does not match inside a character.
        let whole =
            text.bytes[i].is_ascii() || self.charset == Charset::Bytes || text.bytes.is_boundary(i);
        whole.then_some(found.len())
    }

    fn split(&self, text: &Text, mut field: impl FnMut(Range<usize>)) {
        let skip = |mut i| {
            while self.is_blank(text, i) {
                i += 1;
            }
            i
        };
        let len = text.bytes.len();
        let mut i = skip(0);
        while i < len {
            let start = i;
            let ends = |i| self.is_blank(text, i) || self.other(text, i).is_some();
            while i < len && !(self.starts[usize::from(text.bytes[i])] && ends(i)) {
                i += 1;
            }
            field(start..i);
            i = skip(i);
            if let Some(width) = self.other(text, i) {
                i = skip(i + width);
            }
        }
    }
}

/// The result of one part, for the rule that `"$@"` can be no field at all.
#[derive(PartialEq)]
enum Produced {
    Something,
    NoParameters,
}

/// What a parameter stands for.
enum Values {
    One(Option<Bytes>),
    /// The list of `@` or `*`.
    Every(u8, Vec<Bytes>),
}

impl arith::Variables for Shell {
    fn value(&mut self, name: &[u8]) -> Result<Option<Bytes>, Bytes> {
        let value = self.read_value(name);
        let value = value.map_err(|unwind| self.part_failed(unwind))?;
        if value.is_none() && self.is_unbound(name) {
            return Err([name, arith::UNBOUND].concat());
        }
        Ok(value)
    }
    fn assign(&mut self, name: &[u8], value: i64) -> Result<(), Bytes> {
        // The message is already written.
        match self.try_assign(name, value.to_string().into()) {
            Ok(true) => Ok(()),
            _ => Err(Vec::new()),
        }
    }
    fn is_array(&self, name: &[u8]) -> bool {
        self.bash || name == MATCHES
    }
    fn expand(&mut self, name: &[u8], subscript: &[u8]) -> Result<Bytes, Bytes> {
        let name = self.follow(name).0;
        let text = self.given_subscript(&name, subscript);
        text.map_err(|unwind| self.part_failed(unwind))
    }
    fn key(&mut self, name: &[u8], subscript: &[u8]) -> Result<Option<Key>, Bytes> {
        let name = self.follow(name).0;
        if subscript.is_empty() {
            // It has no value, and the expression goes on.
            self.error_about(&[&name[..], b"[]"].concat(), "bad array subscript");
            return Ok(None);
        }
        let key = self.read_key(&name, subscript);
        key.map_err(|unwind| self.part_failed(unwind))
    }
    fn element(&mut self, name: &[u8], key: &Key) -> Result<Option<Bytes>, Bytes> {
        let name = self.follow(name).0;
        let value = Shell::element(self, &name, key);
        if value.is_none() && self.is_unbound(&name) {
            return Err([&name, arith::UNBOUND].concat());
        }
        Ok(value)
    }
    fn assign_element(&mut self, name: &[u8], key: &Key, value: i64) -> Result<(), Bytes> {
        let place = crate::variables::Place {
            name: self.follow(name).0,
            key: Some(key.clone()),
        };
        let status = self.status;
        let result = self.put(&place, value.to_string().into(), false);
        self.status = status;
        result.map_err(|_| Vec::new())
    }
    fn deep(&self) -> bool {
        Host::deep(self)
    }
}

impl Shell {
    /// Whether `set -u` refuses the variable in an expression. An array that
    /// was set is fine, also where it has no element.
    fn is_unbound(&self, name: &[u8]) -> bool {
        let set = |v: &crate::shell::Variable| self.bash && v.is_array() && !v.bare;
        self.option(Opt::NoUnset) && self.with_variable(name, set) != Some(true)
    }

    /// Keep what ends the command while an expression ends without a message
    /// of its own.
    fn part_failed(&mut self, unwind: crate::shell::Unwind) -> Bytes {
        self.failed_part = Some(unwind);
        Bytes::new()
    }

    /// Whether a word is quoted text that makes exactly one field.
    fn is_one_field(&self, word: &Word) -> bool {
        // A name reference can be to all elements of an array.
        let reference = |name: &Bytes| self.variables.get(name).is_some_and(|v| v.reference);
        let single = |part: &Part| match part {
            Part::Lit(_) | Part::Quoted(_) | Part::Command(_) | Part::Arith(_) => true,
            Part::Unparsed { .. } | Part::Late { .. } => true,
            Part::Param(param) => {
                let plain = match &param.name {
                    Name::Var(name) => !reference(name),
                    name => matches!(name, Name::Positional(_)),
                };
                plain && !param.indirect && matches!(param.op, Op::Value | Op::Length)
            }
            _ => false,
        };
        matches!(&word.0[..], [Part::Double(parts)] if parts.iter().all(single))
    }

    /// Expand a command word into fields, with field splitting and pathname
    /// expansion.
    pub fn expand_fields(&mut self, word: &Word, fields: &mut Vec<Bytes>) -> Flow {
        self.expand_into(word, fields, true)
    }

    /// The same, with pathname expansion only if `files` is set.
    pub fn expand_into(&mut self, word: &Word, fields: &mut Vec<Bytes>, files: bool) -> Flow {
        if let [Part::Lit(text)] = &word.0[..] {
            let special = text.iter().any(|b| b"*?[+@!".contains(b));
            // The name of `[` is the commonest word that has one of these.
            if !special || matches!(text[..], [b'[' | b'!']) {
                fields.push(text.clone());
                return Ok(());
            }
        }
        if let [Part::Param(param)] = &word.0[..] {
            // Most values are one field that names no files.
            let value = self.direct_value(param).filter(|value| {
                !value.is_empty()
                    && value
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(b))
            });
            if let Some(value) = value.filter(|value| self.keeps_whole(value)) {
                fields.push(value.clone());
                return Ok(());
            }
        }
        if self.is_one_field(word) {
            fields.push(self.expand_text(word)?);
            return Ok(());
        }
        if word.0.iter().any(|part| matches!(part, Part::Brace(_))) {
            return braces::expand(word, |parts| {
                self.word_fields(parts.iter().copied(), fields, files)
            });
        }
        self.word_fields(word.0.iter(), fields, files)
    }

    /// Expand the parts of a word without braces.
    fn word_fields<'a>(
        &mut self,
        parts: impl Iterator<Item = &'a Part>,
        fields: &mut Vec<Bytes>,
        files: bool,
    ) -> Flow {
        let mut out = Output::new(Role::Fields);
        for part in parts {
            self.part(part, 0, &mut out)?;
        }
        let files = files && !self.option(Opt::NoGlob);
        let is_split = |field: &Text| field.flags.contains(&SPLIT);
        if !out.fields.iter().any(is_split) && !is_split(&out.text) {
            for field in out.fields.into_iter().chain([out.text]) {
                if !field.bytes.is_empty() {
                    self.field(field, fields, files)?;
                }
            }
            return Ok(());
        }
        let ifs = self.value(b"IFS");
        let separators = Separators::new(ifs.as_deref(), || self.charset());
        for text in out.fields.iter().chain([&out.text]) {
            let mut result = Ok(());
            separators.split(text, |range| {
                if result.is_ok() {
                    result = self.field(text.range(range), fields, files);
                }
            });
            result?;
        }
        Ok(())
    }

    /// Add a field after quote removal, or the names of the files that it matches.
    fn field(&mut self, field: Text, fields: &mut Vec<Bytes>, files: bool) -> Flow {
        let field = field.without_marks();
        let groups = self.toggles.is(Toggle::ExtGlob);
        if files && pattern::is_active(&field.bytes, &field.flags, groups) {
            let found = self.found_paths(&field);
            if !found.is_empty() {
                fields.extend(found);
                return Ok(());
            }
            if self.toggles.is(Toggle::FailGlob) {
                self.error(&[b"no match: ", field.bytes()].concat());
                return Err(self.fail_line());
            }
            if self.toggles.is(Toggle::NullGlob) {
                return Ok(());
            }
        }
        fields.push(field.bytes);
        Ok(())
    }

    /// What a pattern outside `[[ ]]` can have.
    pub fn rules(&self) -> Rules {
        Rules {
            charset: self.charset(),
            groups: self.toggles.is(Toggle::ExtGlob),
            folds: self.toggles.is(Toggle::NoCaseMatch),
            ranges: match self.bash {
                false => Ranges::Numbered,
                true if self.toggles.is(Toggle::AsciiRanges) => Ranges::Mixed,
                true => Ranges::Localized,
            },
        }
    }

    /// The files that a pattern names, without those that `GLOBIGNORE` does.
    pub fn found_paths(&self, field: &Text) -> Vec<Bytes> {
        let mut how = Paths {
            rules: Rules {
                folds: self.toggles.is(Toggle::NoCaseGlob),
                ..self.rules()
            },
            dots: self.toggles.is(Toggle::DotGlob),
            deep: self.toggles.is(Toggle::GlobStar),
            itself: !self.toggles.is(Toggle::GlobSkipDots),
        };
        let ignored = self.ignored_names.as_ref();
        let Some(ignored) = ignored.filter(|ignored| !ignored.is_empty()) else {
            return pattern::glob(field, &how, &|| self.collation());
        };
        how.itself = false;
        let charset = how.rules.charset;
        let ignored = ignored.split(|&b| b == b':');
        let localize = |own: Pattern| own.localized(how.rules, &|| self.collation());
        let ignored = ignored.map(|text| localize(Pattern::plain(text, charset)));
        let ignored: Vec<_> = ignored.collect();
        let mut found = pattern::glob(field, &how, &|| self.collation());
        found.retain(|path| !ignored.iter().any(|pattern| pattern.matches(path)));
        found
    }

    /// Whether no character of `IFS` is in a text of plain characters.
    fn keeps_whole(&self, text: &[u8]) -> bool {
        match self.variables.get(&b"IFS"[..]) {
            None => true,
            Some(ifs) if ifs.reference || ifs.own.is_some() => false,
            Some(ifs) => ifs.text().is_none_or(|ifs| {
                ifs.is_ascii() && (ifs == b" \t\n" || !text.iter().any(|b| ifs.contains(b)))
            }),
        }
    }

    /// Expand a word that stays one field, as the value of an assignment.
    pub fn expand_text(&mut self, word: &Word) -> Flow<Bytes> {
        fn is_simple(part: &Part) -> bool {
            match part {
                Part::Lit(_) | Part::Quoted(_) | Part::Arith(_) => true,
                Part::Param(param) => {
                    let direct = matches!(param.name, Name::Var(_) | Name::Positional(_));
                    direct && matches!(param.op, Op::Value) && !param.indirect
                }
                _ => false,
            }
        }
        // Marks for each byte only matter where something else is.
        let simple = |part: &Part| match part {
            Part::Double(parts) => parts.iter().all(is_simple),
            part => is_simple(part),
        };
        if !word.0.iter().all(simple) {
            return Ok(self.expand_at(Role::Value, &word.0, 0)?.bytes);
        }
        let mut text = Vec::new();
        for part in &word.0 {
            match part {
                Part::Double(parts) => {
                    for part in parts {
                        self.simple_part(part, QUOTED, &mut text)?;
                    }
                }
                part => self.simple_part(part, 0, &mut text)?,
            }
        }
        Ok(text)
    }

    fn simple_part(&mut self, part: &Part, flags: u8, text: &mut Bytes) -> Flow {
        match part {
            Part::Lit(own) | Part::Quoted(own) => text.extend_from_slice(own),
            Part::Param(param) if self.direct_value(param).is_some() => {
                text.extend_from_slice(self.direct_value(param).map_or(&[], Vec::as_slice));
            }
            Part::Arith(parts) => write_number(text, self.calculate(parts)?),
            part => {
                let mut out = Output::new(Role::Value);
                self.part(part, flags, &mut out)?;
                text.extend(out.text.without_marks().bytes);
            }
        }
        Ok(())
    }

    /// The same for a word that is no value, as after `case`.
    pub fn expand_single(&mut self, word: &Word) -> Flow<Bytes> {
        Ok(self.expand_one(&word.0, 0)?.bytes)
    }

    pub fn expand_document(&mut self, word: &Word) -> Flow<Bytes> {
        Ok(self.expand_at(Role::HereDocument, &word.0, 0)?.bytes)
    }

    /// Expand a word that can be a pathname pattern.
    pub fn expand_path(&mut self, word: &Word) -> Flow<Text> {
        self.expand_one(&word.0, 0)
    }

    pub fn expand_pattern(&mut self, word: &Word) -> Flow<Pattern> {
        let text = self.expand_one(&word.0, 0)?;
        Ok(Pattern::new(&text, self.rules(), &|| self.collation()))
    }

    /// Whether a text matches the pattern that a word expands to.
    pub fn matches(&mut self, word: &Word, text: &[u8]) -> Flow<bool> {
        let folds = self.toggles.is(Toggle::NoCaseMatch);
        if let ([Part::Lit(own)], false) = (&word.0[..], folds) {
            if let Some(quick) = Quick::new(own, &[], text) {
                return Ok(quick.matches());
            }
        }
        let pattern = self.expand_one(&word.0, 0)?;
        Ok(self.matches_pattern(&pattern, self.toggles.is(Toggle::ExtGlob), text))
    }

    /// Whether a text matches an expanded pattern, which can have `groups`.
    pub fn matches_pattern(&self, pattern: &Text, groups: bool, text: &[u8]) -> bool {
        if !self.toggles.is(Toggle::NoCaseMatch) {
            if let Some(quick) = Quick::new(&pattern.bytes, &pattern.flags, text) {
                return quick.matches();
            }
        }
        let rules = Rules {
            groups,
            ..self.rules()
        };
        Pattern::new(pattern, rules, &|| self.collation()).matches(text)
    }

    fn exact(&self, text: &Text) -> Pattern {
        let rules = Rules {
            folds: false,
            ..self.rules()
        };
        Pattern::new(text, rules, &|| self.collation())
    }

    /// Expand a subscript in a list, which is an expression or the key of a
    /// map.
    pub fn expand_subscript(&mut self, parts: &[Part]) -> Flow<Bytes> {
        Ok(self.expand_one(parts, 0)?.bytes)
    }

    /// The same after the name of its array.
    pub fn expand_subscript_of(&mut self, name: &[u8], parts: &[Part]) -> Flow<Bytes> {
        let role = match self.is_map(name) {
            true => Role::Single,
            false => Role::Value,
        };
        Ok(self.expand_at(role, parts, 0)?.bytes)
    }

    fn expand_one(&mut self, parts: &[Part], flags: u8) -> Flow<Text> {
        self.expand_at(Role::Single, parts, flags)
    }

    fn expand_at(&mut self, role: Role, parts: &[Part], flags: u8) -> Flow<Text> {
        Ok(self.expand_marked(role, parts, flags)?.without_marks())
    }

    /// Expand a word that stays one field, with a mark for each quoted empty
    /// string.
    fn expand_marked(&mut self, role: Role, parts: &[Part], flags: u8) -> Flow<Text> {
        let mut out = Output::new(role);
        for part in parts {
            self.part(part, flags, &mut out)?;
        }
        Ok(out.text)
    }

    /// Expand the text of a prompt as if in a here-document.
    pub fn expand_prompt(&mut self, text: Bytes) -> Flow<Bytes> {
        if !text.iter().any(|b| b"$`\\".contains(b)) {
            return Ok(text);
        }
        // In bash, the commands inside have lines of their own.
        let line = if self.bash { 1 } else { self.line };
        let mut input = Input::fragment(text.clone(), line);
        match Parser::new(&mut input, self).prompt_text() {
            Ok(word) => {
                // A command in the prompt must not change `$?`.
                let (status, substituted) = (self.status, self.substituted);
                let prompt = self.expand_text(&word);
                (self.status, self.substituted) = (status, substituted);
                prompt
            }
            Err(error) if self.bash => {
                let shown = unprotected(text);
                let open = |b| {
                    error
                        .message
                        .ends_with(&[b"matching `", &[b][..], b"'"].concat())
                };
                let message = if open(b'`') {
                    let quote = shown.iter().rposition(|&b| b == b'`').unwrap_or(0);
                    [b"bad substitution: no closing \"`\" in ", &shown[quote..]].concat()
                } else if open(b'}') || open(b'"') {
                    [&shown[..], b": bad substitution"].concat()
                } else {
                    [b"command substitution: ", &error.message[..]].concat()
                };
                self.error(&message);
                let status = self.status;
                let ends = self.abort();
                self.status = status;
                Err(ends)
            }
            Err(_) => Ok(text),
        }
    }

    /// Expand one part. `flags` describe its literal text: `QUOTED` inside
    /// double quotes, or `SPLIT` in the word of an unquoted `${x-word}`.
    fn part(&mut self, part: &Part, flags: u8, out: &mut Output) -> Flow<Produced> {
        let quoted = flags & QUOTED != 0;
        let result = if quoted { QUOTED } else { SPLIT };
        match part {
            Part::Lit(text) => out.text.extend(text, flags),
            Part::Quoted(text) => {
                out.text.extend(text, QUOTED);
                if text.is_empty() {
                    out.text.mark_empty();
                }
            }
            Part::Tilde(user) => {
                // In bash the prefix ends at a colon too.
                let end = user.iter().position(|&b| b == b':');
                let end = end.filter(|_| self.bash).unwrap_or(user.len());
                let (user, rest) = user.split_at(end);
                match self.tilde(user) {
                    Some(home) => {
                        out.text.extend(&home, QUOTED);
                        if home.is_empty() {
                            out.text.mark_empty();
                        }
                    }
                    None => {
                        out.text.push(b'~', flags);
                        out.text.extend(user, flags);
                    }
                }
                out.text.extend(rest, flags);
            }
            Part::Double(parts) => return self.double(parts, out),
            Part::Varying(text) => {
                let hiding = self.lenient() || self.acts_as(42);
                let changes = text.hides && hiding != text.hiding;
                if changes || text.replaces && self.acts_as(42) {
                    let dialect = Dialect {
                        hiding,
                        kept_quotes: self.acts_as(42),
                        lists: false,
                        ..self.dialect()
                    };
                    let mut input = Input::fragment(text.source.clone(), text.line);
                    let parts = Parser::speaking(&mut input, self, dialect).again(text.here);
                    if text.here {
                        return self.double(&parts, out);
                    }
                    let mut result = Produced::Something;
                    for part in &parts {
                        result = self.part(part, flags, out)?;
                    }
                    return Ok(result);
                }
                return self.double(&text.parts, out);
            }
            Part::Command(list) => {
                let text = self.substitute(list)?;
                out.text.extend(&text, result);
            }
            Part::Unparsed { text, line } => {
                let mut input = Input::text(text.clone(), *line);
                let text =
                    self.capture(true, |shell| shell.run(&mut input, "command substitution"))?;
                out.text.extend(&text, result);
            }
            Part::Late { text, line } => {
                let mut input = Input::text(text.clone(), *line);
                let list = Parser::new(&mut input, self).whole().map_err(|error| {
                    self.syntax_error(error, "command substitution");
                    self.fail_line()
                })?;
                let text = self.substitute(&Rc::new(list))?;
                out.text.extend(&text, result);
            }
            Part::Arith(parts) => {
                let mut number = Vec::new();
                write_number(&mut number, self.calculate(parts)?);
                out.text.extend(&number, result);
            }
            Part::Param(param) => return self.param(param, flags, out),
            Part::Process { list, read } => {
                let name = self.process(list, *read)?;
                out.text.extend(name.as_bytes(), QUOTED);
            }
            // Only a word that makes several has these.
            Part::Brace(_) | Part::Raw(_) => out.text.extend(&written(part), flags),
        }
        Ok(Produced::Something)
    }

    /// Expand text in double quotes.
    fn double(&mut self, parts: &[Part], out: &mut Output) -> Flow<Produced> {
        let before = (out.fields.len(), out.text.bytes.len());
        let mut none = false;
        for part in parts {
            none |= self.part(part, QUOTED, out)? == Produced::NoParameters;
        }
        if before == (out.fields.len(), out.text.bytes.len()) {
            if none {
                return Ok(Produced::NoParameters);
            }
            out.text.mark_empty();
        }
        Ok(Produced::Something)
    }

    /// Expand an arithmetic expression and evaluate it.
    pub fn calculate(&mut self, parts: &[Part]) -> Flow<i64> {
        self.calculate_for(parts)?
            .map_err(|message| self.arithmetic_error(&message, b""))
    }

    /// The same, with the error of the expression as a message.
    fn calculate_for(&mut self, parts: &[Part]) -> Flow<Result<i64, Bytes>> {
        let (text, made) = self.expression(parts)?;
        Ok(arith::evaluate_expanded(&text, &made, self))
    }

    /// The text of an expression after its expansions, and which of it they
    /// made.
    pub fn expression<'a>(&mut self, parts: &'a [Part]) -> Flow<(Cow<'a, [u8]>, Vec<bool>)> {
        if let [Part::Lit(text)] = parts {
            return Ok((text.into(), Vec::new()));
        }
        let text = self.expand_at(Role::Value, parts, 0)?;
        let made = text.flags.iter().map(|&f| f == SPLIT).collect();
        Ok((text.bytes.into(), made))
    }

    /// Evaluate a subscript to read an element. One that is out of range
    /// writes a message and has no key.
    pub fn read_key(&mut self, name: &[u8], subscript: &[u8]) -> Flow<Option<Key>> {
        let key = self.find_key(name, subscript)?;
        if key.is_none() && self.bash {
            self.error_about(name, BAD_SUBSCRIPT);
            self.pass_error()?;
        }
        Ok(key)
    }

    fn find_key(&mut self, name: &[u8], subscript: &[u8]) -> Flow<Option<Key>> {
        if self.is_map(name) && subscript.is_empty() {
            return Ok(None);
        }
        if self.is_map(name) || !self.bash && subscript.trim_ascii().is_empty() {
            return self.key(name, subscript).map(Some);
        }
        let index = self.evaluate_text(subscript, b"")?;
        Ok(self.index(name, index).map(Key::Index))
    }

    /// The element for `${#name[subscript]}`, where a subscript that is out of
    /// range ends the command.
    fn element_to_count(&mut self, name: &[u8], subscript: &[Part]) -> Flow<Option<Bytes>> {
        let name = self.follow(name).0;
        let text = self.expand_subscript_of(&name, subscript)?;
        let Some(key) = self.find_key(&name, &text)? else {
            let shown = [&written_all(subscript)[..], b"]"].concat();
            self.error_about(&shown, BAD_SUBSCRIPT);
            return Err(self.fail_line());
        };
        Ok(self.element(&name, &key))
    }

    /// The value of an element for `${name[subscript]}`.
    fn read_element(&mut self, name: &[u8], subscript: &[Part]) -> Flow<Option<Bytes>> {
        let name = self.follow(name).0;
        let subscript = self.expand_subscript_of(&name, subscript)?;
        let key = self.read_key(&name, &subscript)?;
        Ok(key.and_then(|key| self.element(&name, &key)))
    }

    /// The value of a parameter other than the lists.
    fn parameter(&mut self, name: &Name) -> Flow<Option<Bytes>> {
        Ok(match name {
            Name::Element(name, subscript) => return self.read_element(name, subscript),
            Name::Elements(..) => None,
            Name::Var(name) => return self.read_value(name),
            Name::Positional(0) => Some(self.name.clone()),
            Name::Positional(n) => self.parameters.get(n - 1).cloned(),
            Name::Special(b) => Some(match b {
                b'#' => self.parameters.len().to_string().into(),
                b'?' => self.status.to_string().into(),
                b'$' => self.pid.to_string().into(),
                b'!' => match self.background {
                    Some(pid) => pid.to_string().into(),
                    None => return Ok(None),
                },
                _ => self.flags(),
            }),
        })
    }

    /// The text of a variable or a positional parameter that needs nothing
    /// else to be read.
    fn plain_value(&self, name: &Name) -> Option<&Bytes> {
        match name {
            Name::Var(name) => {
                let variable = self.variables.get(name)?;
                let plain = !variable.reference && variable.own.is_none();
                variable.text().filter(|_| plain)
            }
            Name::Positional(n) => self.parameters.get(n.checked_sub(1)?),
            _ => None,
        }
    }

    /// The same for `$name` and `${name}`, and for no operation.
    fn direct_value(&self, param: &Param) -> Option<&Bytes> {
        let direct = matches!(param.op, Op::Value) && !param.indirect;
        self.plain_value(&param.name).filter(|_| direct)
    }

    /// Whether the expansion of these parts cannot fail or change the shell.
    pub fn is_settled(&self, parts: &[Part]) -> bool {
        parts.iter().all(|part| match part {
            Part::Lit(_) | Part::Quoted(_) => true,
            Part::Double(parts) => self.is_settled(parts),
            Part::Param(param) => self.direct_value(param).is_some(),
            _ => false,
        })
    }

    /// The name that a redirection makes of its word, or nothing if the expansion can
    /// fail, change the shell, or depend on which files there are.
    pub fn settled_name(&mut self, word: &Word) -> Flow<Option<Bytes>> {
        let plain = |text: &[u8]| !text.iter().any(|b| b"*?[(\\".contains(b));
        let steady = word.0.iter().all(|part| match part {
            Part::Lit(text) => plain(text),
            Part::Param(param) => self.direct_value(param).is_some_and(|text| plain(text)),
            _ => true,
        });
        if !steady || !self.is_settled(&word.0) {
            return Ok(None);
        }
        if !self.lenient() {
            return self.expand_single(word).map(Some);
        }
        let mut fields = Vec::new();
        self.expand_into(word, &mut fields, false)?;
        Ok(fields.pop().filter(|_| fields.is_empty()))
    }

    fn param(&mut self, param: &Param, flags: u8, out: &mut Output) -> Flow<Produced> {
        if let Some(value) = self.direct_value(param) {
            let quoted = flags & QUOTED != 0;
            out.text.extend(value, if quoted { QUOTED } else { SPLIT });
            return Ok(Produced::Something);
        }
        match &param.op {
            Op::Bad(text) => {
                self.error_about(text, "bad substitution");
                return Err(self.fail_substitution());
            }
            Op::Failed(message) => {
                self.error(message);
                return Err(self.fail_line());
            }
            _ if matches!(&param.name, Name::Element(_, parts) if parts.is_empty() && self.bash) => {
                let name = [b"${", &spelled(&param.name)[..], b"}"].concat();
                self.error_about(&name, "bad substitution");
                return Err(self.fail_substitution());
            }
            Op::Keys => {
                let Name::Elements(name, every) = &param.name else {
                    return Ok(Produced::Something);
                };
                let keys = self.elements(name).into_iter().map(|(key, _)| key.text());
                return self.emit(*every, keys.collect(), flags, out);
            }
            Op::Names(every) => {
                let Name::Var(prefix) = &param.name else {
                    return Ok(Produced::Something);
                };
                let set = |name: &&Bytes| {
                    let set = |v: &Variable| match v.own {
                        Some(own) => !matches!(own, Own::Functions) || !self.frames.is_empty(),
                        None => !matches!(v.value, Value::Unset),
                    };
                    name.starts_with(prefix) && self.variables.get(*name).is_some_and(set)
                };
                let mut names: Vec<_> = self.names().filter(set).cloned().collect();
                names.sort_unstable();
                return self.emit(*every, names, flags, out);
            }
            _ => {}
        }
        if !param.indirect {
            return self.operate(param, &param.name, flags, out);
        }
        // For a name reference, this is the name that it leads to.
        if let Name::Var(name) = &param.name {
            let reference = self.variables.get(name).filter(|v| v.reference);
            if let Some(mut target) = reference.and_then(|v| v.text()).cloned() {
                if self.is_reference(&target) && target != *name {
                    let (last, subscript) = self.follow(&target);
                    target = last;
                    if let Some(subscript) = subscript {
                        target = [&target[..], b"[", &subscript, b"]"].concat();
                    }
                }
                let result = if flags & QUOTED != 0 { QUOTED } else { SPLIT };
                out.text.extend(&target, result);
                return Ok(Produced::Something);
            }
        }
        let value = match &param.name {
            Name::Special(b'@' | b'*') => {
                let list = &self.parameters;
                (!list.is_empty()).then(|| list.join(&b' '))
            }
            name => self.parameter(name)?,
        };
        let Some(value) = value else {
            let mut text = spelled(&param.name);
            // Nothing can be where the name would be, but only in a variable
            // that there is.
            let known = match &param.name {
                Name::Var(_) => false,
                Name::Element(name, _) => self.with_variable(name, |_| ()).is_some(),
                name => matches!(name, Name::Positional(_) | Name::Special(_)),
            };
            if known {
                text.insert(0, b'!');
            }
            if !known || matches!(param.op, Op::Test { action: b'=', .. }) {
                self.error_about(&text, "invalid indirect expansion");
                return Err(self.fail_line());
            }
            if matches!(param.op, Op::Test { .. }) {
                return self.operate(param, &Name::Var(Vec::new()), flags, out);
            }
            if self.option(Opt::NoUnset) {
                self.error_about(&text, "unbound variable");
                return Err(self.fail_expansion());
            }
            return Ok(Produced::Something);
        };
        let Some(name) = self.named(&value)? else {
            self.error_about(&value, "invalid variable name");
            return Err(self.fail_line());
        };
        self.operate(param, &name, flags, out)
    }

    /// The parameter that a string names.
    fn named(&mut self, text: &[u8]) -> Flow<Option<Name>> {
        if !text.is_empty() && text.iter().all(u8::is_ascii_digit) {
            let number = std::str::from_utf8(text).ok().and_then(|n| n.parse().ok());
            return Ok(Some(Name::Positional(number.unwrap_or(usize::MAX))));
        }
        if let [b] = text {
            if b"@*#?-$!".contains(b) {
                return Ok(Some(Name::Special(*b)));
            }
        }
        Ok(match split_reference(text) {
            None => None,
            Some((name, None)) => Some(Name::Var(name.to_vec())),
            Some((name, Some([every @ (b'@' | b'*')]))) => {
                Some(Name::Elements(name.to_vec(), *every))
            }
            Some((name, Some(subscript))) => {
                let real = self.follow(name).0;
                let subscript = self.subscript_text(&real, subscript)?;
                Some(Name::Element(name.to_vec(), vec![Part::Quoted(subscript)]))
            }
        })
    }

    /// What a parameter stands for before its operation.
    fn values(&mut self, name: &Name, op: &Op) -> Flow<Values> {
        Ok(match name {
            Name::Special(b @ (b'@' | b'*')) => {
                let mut list = self.parameters.clone();
                if let Op::Slice { .. } = op {
                    list.insert(0, self.name.clone());
                }
                Values::Every(*b, list)
            }
            Name::Elements(name, b) => Values::Every(*b, self.element_values(name)),
            Name::Var(name) => {
                let every = |(target, subscript): (Bytes, Option<Bytes>)| match subscript?[..] {
                    [every @ (b'@' | b'*')] => Some((target, every)),
                    _ => None,
                };
                let reference = self.variables.get(name).is_some_and(|v| v.reference);
                let list = reference.then(|| self.follow(name)).and_then(every);
                let Some((target, every)) = list else {
                    return Ok(Values::One(self.read_value(name)?));
                };
                let values = self.element_values(&target);
                if matches!(op, Op::Value) {
                    return Ok(Values::Every(every, values));
                }
                // Any other operation is on the text that they make.
                let joint = match every {
                    b'@' => b" ".to_vec(),
                    _ => self.joint(),
                };
                Values::One((!values.is_empty()).then(|| values.join(&joint[..])))
            }
            name => Values::One(self.parameter(name)?),
        })
    }

    /// What goes between the values of `*`: the first character of `IFS`.
    fn joint(&self) -> Bytes {
        let mut ifs = self.value(b"IFS").unwrap_or_else(|| b" ".to_vec());
        ifs.truncate(self.charset().first(&ifs));
        ifs
    }

    /// Expand the parameter `name` with the operation of `param`, which can
    /// name another one.
    fn operate(
        &mut self,
        param: &Param,
        name: &Name,
        flags: u8,
        out: &mut Output,
    ) -> Flow<Produced> {
        let op = &param.op;
        let quoted = flags & QUOTED != 0;
        let result = if quoted { QUOTED } else { SPLIT };
        if let (Op::Length, Name::Elements(own, _) | Name::Element(own, _)) = (op, name) {
            // An element can be missing, but not the whole array.
            let has = self.with_variable(own, |v| v.is_array() && !v.bare);
            if self.option(Opt::NoUnset) && has != Some(true) {
                self.error_about(own, "unbound variable");
                return Err(self.abort());
            }
        }
        if let (Op::Length, Name::Elements(name, _)) = (op, name) {
            let count = self.element_count(name).to_string();
            out.text.extend(count.as_bytes(), result);
            return Ok(Produced::Something);
        }
        let values = match (op, name) {
            (Op::Length, Name::Element(name, subscript)) if self.bash => {
                Values::One(self.element_to_count(name, subscript)?)
            }
            // There not even the name of the shell comes first.
            (Op::Slice { .. }, Name::Special(b @ (b'@' | b'*')))
                if param.indirect && self.parameters.is_empty() =>
            {
                Values::Every(*b, Vec::new())
            }
            _ => self.values(name, op)?,
        };
        if let Op::Test {
            colon,
            action,
            word,
        } = op
        {
            let missing = match &values {
                Values::One(None) => true,
                Values::One(Some(value)) => *colon && value.is_empty(),
                Values::Every(_, list) => {
                    // One without text counts as text if a name leads to it.
                    let blank = list.len() == 1 && list[0].is_empty() && !param.indirect;
                    list.is_empty() || *colon && blank
                }
            };
            match (action, missing) {
                (b'+', true) => {
                    return Ok(match values {
                        Values::Every(b'@', list) if list.is_empty() => Produced::NoParameters,
                        _ => Produced::Something,
                    })
                }
                (b'+', false) | (b'-', true) => {
                    let flags = if quoted { QUOTED } else { SPLIT };
                    for part in &word.0 {
                        self.part(part, flags, out)?;
                    }
                    return Ok(Produced::Something);
                }
                (b'=', true) => {
                    let place = match name {
                        Name::Var(name) if !name.is_empty() => Some(self.place(name, None)?),
                        Name::Element(name, subscript) => {
                            let subscript = self.expand_subscript_of(name, subscript)?;
                            Some(self.place(name, Some(&subscript))?)
                        }
                        _ => None,
                    };
                    let Some(place) = place else {
                        let name = [b"$", &spelled(name)[..]].concat();
                        self.error_about(&name, "cannot assign in this way");
                        return Err(self.abort());
                    };
                    let value = self.expand_at(Role::Value, &word.0, flags & QUOTED)?;
                    let value = value.bytes;
                    let before = self.acts_as(51).then(|| value.clone());
                    self.put(&place, value, false)?;
                    let after = || self.place_value(&place).unwrap_or_default();
                    let value = before.unwrap_or_else(after);
                    out.text.extend(&value, result);
                    return Ok(Produced::Something);
                }
                (_, true) => {
                    let mut message = self.expand_one(&word.0, flags & QUOTED)?.bytes;
                    if word.0.is_empty() {
                        message = if *colon {
                            b"parameter null or not set".to_vec()
                        } else {
                            b"parameter not set".to_vec()
                        };
                    }
                    let mut text = spelled(&param.name);
                    if param.indirect {
                        text.insert(0, b'!');
                    }
                    self.error(&[&text[..], b": ", &message].concat());
                    return Err(self.fail_expansion());
                }
                _ => {}
            }
        }
        match values {
            Values::One(value) => {
                // Neither has a length without an error in the original.
                let counted = matches!(op, Op::Length)
                    && match name {
                        Name::Element(..) | Name::Special(_) => true,
                        Name::Var(name) if self.is_reference(name) => self.follow(name).1.is_some(),
                        _ => false,
                    };
                let excused = counted || matches!(op, Op::Test { .. });
                if value.is_none() && self.option(Opt::NoUnset) && !excused {
                    let mut text = spelled(&param.name);
                    if param.indirect {
                        text.insert(0, b'!');
                    } else if param.bare && !matches!(name, Name::Var(_)) {
                        text.insert(0, b'$');
                    }
                    self.error_about(&text, "unbound variable");
                    return Err(self.fail_expansion());
                }
                // Nothing is expanded for a change to nothing.
                let changes = match (&value, op) {
                    (None, Op::Length) => true,
                    (Some(value), Op::Trim { .. }) if self.bash => !value.is_empty(),
                    _ => value.is_some(),
                };
                let value = match op {
                    Op::Transform(letter) => self.transform_one(param, name, value, letter)?,
                    _ if !changes => value,
                    _ => {
                        let mut value = vec![value.unwrap_or_default()];
                        self.change(&shown(param, name), op, &mut value)?;
                        value.pop()
                    }
                };
                out.text.extend(&value.unwrap_or_default(), result);
                Ok(Produced::Something)
            }
            Values::Every(_, list) if matches!(op, Op::Length) => {
                out.text.extend(list.len().to_string().as_bytes(), result);
                Ok(Produced::Something)
            }
            Values::Every(every, mut list) => {
                // What an operation on no value or on one without text expands
                // depends on the place. The case `expansions-skipped` shows it.
                let skips = match op {
                    // These describe the array itself.
                    Op::Transform(letter) if matches!(letter[..], [b'A' | b'a']) => false,
                    _ if list.is_empty() => true,
                    Op::Trim { .. } if matches!(&list[..], [only] if only.is_empty()) => {
                        match out.role {
                            Role::HereDocument => matches!(name, Name::Special(b'*')),
                            Role::Value => !quoted && self.is_text(name),
                            Role::Fields | Role::Single => !quoted,
                        }
                    }
                    _ => false,
                };
                match op {
                    _ if self.bash && skips => {}
                    Op::Transform(letter) => {
                        let words = every == b'@' && flags & QUOTED != 0;
                        list = self.transform_every(param, name, list, letter, words)?;
                    }
                    Op::Slice { offset, length } => {
                        let length = length.as_deref();
                        let shown = shown(param, name);
                        list = self.slice_list(&shown, name, list, offset, length)?;
                    }
                    _ => self.change(&shown(param, name), op, &mut list)?,
                }
                self.emit(every, list, flags, out)
            }
        }
    }

    /// Put the words of a list in the output.
    fn emit(
        &mut self,
        every: u8,
        values: Vec<Bytes>,
        flags: u8,
        out: &mut Output,
    ) -> Flow<Produced> {
        let quoted = flags & QUOTED != 0;
        let result = if quoted { QUOTED } else { SPLIT };
        if values.is_empty() {
            return Ok(if every == b'@' {
                Produced::NoParameters
            } else {
                Produced::Something
            });
        }
        let joint = self.joint();
        let first = &joint[..];
        // Between unquoted values a separator that is not white space is part
        // of the text to split, where it also ends an empty field.
        let blank = matches!(first, b"" | b" " | b"\t" | b"\n");
        let separate = out.splits() && if quoted { every == b'@' } else { blank };
        let joint = match every {
            b'@' if !out.splits() => b" ",
            _ => first,
        };
        for (i, value) in values.iter().enumerate() {
            if i > 0 && separate {
                out.next_field();
            } else if i > 0 {
                out.text.extend(joint, result);
            }
            out.text.extend(value, result);
            if separate && quoted && value.is_empty() {
                out.text.mark_empty();
            }
        }
        Ok(Produced::Something)
    }

    /// Whether the name with `[@]` or `[*]` is that of a variable with text.
    fn is_text(&self, name: &Name) -> bool {
        let text = |v: &Variable| matches!(v.value, Value::Text(_));
        matches!(name, Name::Elements(name, _) if self.with_variable(name, text) == Some(true))
    }

    /// Apply an operation to each value. An error shows the parameter.
    fn change(&mut self, shown: &[u8], op: &Op, values: &mut [Bytes]) -> Flow {
        match op {
            Op::Length => {
                for value in values {
                    let count = operations::count(value, self.charset());
                    *value = count.to_string().into();
                }
            }
            Op::Trim {
                suffix,
                longest,
                pattern,
            } => {
                let text = self.expand_one(&pattern.0, 0)?;
                let mut pattern = None;
                for value in values {
                    let quick = Quick::new(&text.bytes, &text.flags, value);
                    let len = match quick {
                        Some(quick) => quick.part(*suffix, *longest),
                        None => {
                            let pattern = pattern.get_or_insert_with(|| self.exact(&text));
                            pattern.part(value, *suffix, *longest)
                        }
                    };
                    let len = len.unwrap_or(0);
                    if *suffix {
                        value.truncate(value.len() - len);
                    } else {
                        value.drain(..len);
                    }
                }
            }
            Op::Slice { offset, length } => {
                for value in values {
                    let part = self.slice(shown, value, offset, length.as_deref())?;
                    *value = part.unwrap_or_default();
                }
            }
            Op::Replace {
                place,
                pattern,
                text,
            } => {
                let pattern = self.expand_pattern(pattern)?;
                let pieces = self.replacement(text)?;
                let charset = self.charset();
                for value in values {
                    *value = operations::replace(value, *place, &pattern, &pieces, charset);
                }
            }
            Op::Case {
                letter,
                all,
                pattern,
            } => {
                // A pattern of only quotes matches nothing, and none at all
                // matches every character.
                let text = self.expand_marked(Role::Single, &pattern.0, 0)?;
                let every = text.bytes.is_empty();
                let pattern = (!every).then(|| self.exact(&text.without_marks()));
                let charset = self.charset();
                for value in values {
                    *value =
                        operations::change_case(value, *letter, *all, pattern.as_ref(), charset);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn negative_length(&mut self, length: Option<&[Part]>) -> crate::shell::Unwind {
        let written = written_all(length.unwrap_or_default());
        self.error_about(&written, "substring expression < 0");
        self.status = 1;
        crate::shell::Unwind::Discard
    }

    /// The two numbers of `${name:offset:length}`. The second does not count
    /// after an offset that does not fit. An error shows the parameter.
    fn bounds(
        &mut self,
        shown: &[u8],
        offset: &[Part],
        length: Option<&[Part]>,
        fits: impl Fn(i64) -> bool,
    ) -> Flow<Option<(i64, Option<i64>)>> {
        let mut number = |parts: &[Part]| {
            let number = self.calculate_for(parts)?;
            number.map_err(|message| self.arithmetic_error(&message, shown))
        };
        let offset = number(offset)?;
        if !fits(offset) {
            return Ok(None);
        }
        Ok(Some((offset, length.map(number).transpose()?)))
    }

    /// `${name:offset:length}`, or none if the offset does not fit.
    fn slice(
        &mut self,
        shown: &[u8],
        value: &[u8],
        offset: &[Part],
        length: Option<&[Part]>,
    ) -> Flow<Option<Bytes>> {
        let size = operations::count(value, self.charset()) as i64;
        let fits = |offset: i64| (-size..=size).contains(&offset);
        let Some((offset, count)) = self.bounds(shown, offset, length, fits)? else {
            return Ok(None);
        };
        let part = operations::slice(value, offset, count, self.charset());
        part.map(Some).map_err(|_| self.negative_length(length))
    }

    /// `${array[@]:offset:length}` and `${@:offset:length}`. The offset is a
    /// subscript, and the length counts elements. A variable that is no array
    /// has its characters.
    fn slice_list(
        &mut self,
        shown: &[u8],
        name: &Name,
        list: Vec<Bytes>,
        offset: &[Part],
        length: Option<&[Part]>,
    ) -> Flow<Vec<Bytes>> {
        if self.is_text(name) {
            let value = list.concat();
            let part = self.slice(shown, &value, offset, length)?;
            return Ok(part.into_iter().collect());
        }
        let array = matches!(name, Name::Elements(name, _) if !self.is_map(name));
        let indexes = match name {
            Name::Elements(name, _) if array => {
                let elements = self.elements(name).into_iter();
                let indexes = elements.map(|(key, _)| match key {
                    Key::Index(index) => index,
                    Key::Name(_) => 0,
                });
                indexes.collect()
            }
            // Those of a map count from 1.
            Name::Elements(..) => (1..=list.len() as u64).collect(),
            _ => (0..list.len() as u64).collect::<Vec<_>>(),
        };
        // Wider, because the last index can be the greatest number.
        let end = indexes.last().map_or(0, |last| i128::from(*last) + 1);
        let start = |offset: i64| match i128::from(offset) {
            offset @ 0.. => offset,
            offset => offset + end,
        };
        let elements = matches!(name, Name::Elements(..));
        let fits = |offset| match start(offset) {
            0 => true,
            start => start > 0 && (start < end || !elements && start == end),
        };
        let Some((offset, count)) = self.bounds(shown, offset, length, fits)? else {
            return Ok(Vec::new());
        };
        if count.is_some_and(|count| count < 0) {
            return Err(self.negative_length(length));
        }
        let start = start(offset);
        let count = count.map_or(usize::MAX, |count| count as usize);
        let kept = indexes.into_iter().zip(list);
        let kept = kept.filter(|(index, _)| i128::from(*index) >= start);
        Ok(kept.map(|(_, value)| value).take(count).collect())
    }

    /// The replacement of `${name/pattern/text}`, in pieces. What the pattern
    /// matched goes between them, which `&` stands for.
    fn replacement(&mut self, word: &Word) -> Flow<Vec<Bytes>> {
        let text = self.expand_one(&word.0, 0)?;
        if !self.toggles.is(Toggle::PatSub) {
            return Ok(vec![text.bytes]);
        }
        let mut pieces = vec![Vec::new()];
        let mut i = 0;
        while let Some(&b) = text.bytes.get(i) {
            let plain = !text.is_quoted(i);
            let next = text.bytes.get(i + 1).filter(|_| plain && b == b'\\');
            i += 1;
            if plain && b == b'&' {
                pieces.push(Vec::new());
                continue;
            }
            let byte = match next {
                Some(b'&' | b'\\') => {
                    i += 1;
                    text.bytes[i - 1]
                }
                _ => b,
            };
            pieces.last_mut().into_iter().for_each(|p| p.push(byte));
        }
        Ok(pieces)
    }

    /// The attributes of a variable, for `${name@a}` and `${name@A}`.
    fn attributes(&self, name: &Name) -> Option<String> {
        let (Name::Var(name) | Name::Element(name, _) | Name::Elements(name, _)) = name else {
            return Some(String::new());
        };
        self.with_variable(name, |v| v.attributes())
    }

    fn variable_name(&self, name: &Name) -> Option<Bytes> {
        match name {
            Name::Var(name) | Name::Element(name, _) | Name::Elements(name, _) => {
                Some(self.follow(name).0)
            }
            _ => None,
        }
    }

    /// `${name@letter}` for one value.
    fn transform_one(
        &mut self,
        param: &Param,
        name: &Name,
        value: Option<Bytes>,
        operator: &[u8],
    ) -> Flow<Option<Bytes>> {
        let letter = letter_of(operator);
        let charset = self.charset();
        // A reference to no variable or to a whole array describes nothing.
        let vague = |name: &Bytes| {
            let (target, subscript) = self.follow(name);
            match &subscript {
                Some(subscript) => matches!(subscript[..], [b'@' | b'*']),
                None => self.is_reference(&target),
            }
        };
        if b"Aa".contains(&letter) && matches!(name, Name::Var(name) if vague(name)) {
            return Ok(None);
        }
        if letter == b'a' {
            return Ok(self.attributes(name).map(Into::into));
        }
        if letter == b'A' {
            let Some(own) = self.variable_name(name) else {
                return Ok(None);
            };
            let attributes = self.attributes(name).unwrap_or_default();
            if value.is_none() && attributes.is_empty() {
                return Ok(None);
            }
            let mut text = own;
            if !attributes.is_empty() {
                text.splice(0..0, format!("declare -{attributes} ").bytes());
            }
            if let Some(value) = value {
                text.push(b'=');
                text.extend(quote::always(&value, charset));
            }
            return Ok(Some(text));
        }
        match value {
            Some(_) if !b"UuLQEPKk".contains(&letter) => {
                Err(self.no_transform(param, name, operator))
            }
            Some(value) => self.transform(value, letter).map(Some),
            None => Ok(None),
        }
    }

    /// Report text that is no operator. That ends a script.
    fn no_transform(&mut self, param: &Param, name: &Name, text: &[u8]) -> crate::shell::Unwind {
        let text = [
            b"${",
            &shown(param, name)[..],
            b"@",
            text,
            b"}: bad substitution",
        ];
        self.error(&text.concat());
        let unwind = self.fail_expansion();
        self.status = 1;
        unwind
    }

    fn transform(&mut self, value: Bytes, letter: u8) -> Flow<Bytes> {
        let charset = self.charset();
        Ok(match letter {
            b'Q' | b'K' | b'k' => quote::always(&value, charset),
            b'U' => operations::change_case(&value, b'^', true, None, charset),
            b'u' => operations::change_case(&value, b'^', false, None, charset),
            b'L' => operations::change_case(&value, b',', true, None, charset),
            b'E' => {
                let mut source = Vec::new();
                let mut bytes = value.iter();
                while let Some(&b) = bytes.next() {
                    source.extend((b == b'\'').then_some(b'\\'));
                    source.push(b);
                    if b == b'\\' {
                        // One at the end stands for itself.
                        source.push(bytes.next().copied().unwrap_or(b'\\'));
                    }
                }
                source.push(b'\'');
                let mut input = Input::fragment(source, self.line);
                Parser::new(&mut input, self).escapes().unwrap_or(value)
            }
            b'P' => self.expand_shown_prompt(value)?,
            _ => value,
        })
    }

    /// `${array[@]@letter}` and `${@@letter}`. The command that `A` makes is
    /// several words if `words` says so.
    fn transform_every(
        &mut self,
        param: &Param,
        name: &Name,
        list: Vec<Bytes>,
        operator: &[u8],
        words: bool,
    ) -> Flow<Vec<Bytes>> {
        let letter = letter_of(operator);
        let charset = self.charset();
        let ifs = self.value(b"IFS").unwrap_or_else(|| b" \t\n".to_vec());
        let split = |text| {
            if words {
                command_words(text, &ifs)
            } else {
                vec![text]
            }
        };
        let array = match name {
            Name::Elements(name, _) => Some(self.follow(name).0),
            _ => None,
        };
        let text = self.is_text(name);
        match (letter, array) {
            (b'A', None) if list.is_empty() => Ok(list),
            // A reference to no variable describes nothing.
            (b'A' | b'a', Some(array)) if self.is_reference(&array) => Ok(Vec::new()),
            (b'A', None) => {
                let words = list.iter().map(|value| quote::always(value, charset));
                let words: Vec<_> = words.collect();
                Ok(split([&b"set -- "[..], &words.join(&b' ')].concat()))
            }
            (b'A', Some(array)) => {
                if self.with_variable(&array, |v| v.is_array()) == Some(false) {
                    let value = list.into_iter().next();
                    let text = self.transform_one(param, name, value, operator)?;
                    return Ok(text.into_iter().collect());
                }
                let text = self.with_variable(&array, |v| v.declaration(&array, charset));
                Ok(text.map_or(Vec::new(), split))
            }
            (b'a', array) => {
                let attributes = self.attributes(name).unwrap_or_default();
                let unset = |v: &Variable| v.bare || matches!(v.value, Value::Unset);
                let unset =
                    array.is_some_and(|name| self.with_variable(&name, unset) == Some(true));
                let count = match text || unset {
                    true => usize::from(!attributes.is_empty()),
                    false => list.len(),
                };
                Ok(vec![attributes.into(); count])
            }
            (b'P', _) if text && list.concat().is_empty() => Ok(Vec::new()),
            (b'K' | b'k', Some(array)) if !text => {
                let is_map = self.is_map(&array);
                let elements = self.elements(&array);
                if letter == b'k' {
                    let words = elements
                        .into_iter()
                        .flat_map(|(key, value)| [key.text(), value]);
                    return Ok(words.collect());
                }
                let mut text = Vec::new();
                for (i, (key, value)) in elements.into_iter().enumerate() {
                    if i > 0 && !is_map {
                        text.push(b' ');
                    }
                    match key {
                        Key::Index(index) => text.extend(index.to_string().bytes()),
                        Key::Name(key) => text.extend(quote::key(&key, charset)),
                    }
                    text.push(b' ');
                    text.extend(quote::value(&value, charset));
                    if is_map {
                        text.push(b' ');
                    }
                }
                Ok(vec![text])
            }
            _ if !list.is_empty() && !b"UuLQEPKk".contains(&letter) => {
                Err(self.no_transform(param, name, operator))
            }
            _ => {
                let values = list.into_iter();
                values.map(|value| self.transform(value, letter)).collect()
            }
        }
    }

    /// Report a name that cannot be a variable.
    pub fn check_name(&mut self, command: &str, name: &[u8]) -> bool {
        if is_name(name) {
            return true;
        }
        let mut message = Vec::new();
        if !command.is_empty() {
            message.extend(command.as_bytes());
            message.extend(b": ");
        }
        message.push(b'`');
        message.extend(name);
        message.extend(b"': not a valid identifier");
        self.error(&message);
        false
    }

    /// Split a line for `read` into at most `count` fields. The last one
    /// keeps the separators inside it. `escaped` marks literal bytes.
    pub fn split_line(&self, line: &[u8], escaped: &[bool], count: usize) -> Vec<Bytes> {
        let ifs = self.value(b"IFS");
        let separators = Separators::new(ifs.as_deref(), || self.charset());
        let flags = escaped.iter().map(|&e| if e { QUOTED } else { SPLIT });
        let text = Text {
            bytes: line.to_vec(),
            flags: flags.collect(),
        };
        let len = line.len();
        let skip = |mut i| {
            while separators.is_blank(&text, i) {
                i += 1;
            }
            i
        };
        let mut fields = Vec::new();
        let mut i = skip(0);
        while i < len && fields.len() + 1 < count {
            let start = i;
            while i < len && !separators.is_blank(&text, i) && separators.other(&text, i).is_none()
            {
                i += 1;
            }
            fields.push(line[start..i].to_vec());
            i = skip(i);
            if let Some(width) = separators.other(&text, i) {
                i = skip(i + width);
            }
        }
        if i < len {
            let mut end = len;
            while end > i && separators.is_blank(&text, end - 1) {
                end -= 1;
            }
            // One field with a final separator drops it, as splitting does.
            let mut rest = Vec::new();
            separators.split(&text.range(i..end), |range| rest.push(range));
            if let [only] = &rest[..] {
                end = i + only.len();
            }
            fields.push(line[i..end].to_vec());
        }
        fields
    }
}

/// Add a number in decimal digits.
fn write_number(text: &mut Bytes, value: i64) {
    let mut digits = [0; 20];
    let mut from = digits.len();
    let mut rest = value.unsigned_abs();
    loop {
        from -= 1;
        digits[from] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if value < 0 {
        from -= 1;
        digits[from] = b'-';
    }
    text.extend_from_slice(&digits[from..]);
}

/// The operator of `${name@...}`, or 0 for text that is none.
fn letter_of(operator: &[u8]) -> u8 {
    match operator {
        [letter] => *letter,
        _ => 0,
    }
}

/// The parameter that `param` works on, for a message.
fn shown(param: &Param, name: &Name) -> Bytes {
    match param.indirect {
        true => [&b"!"[..], &spelled(&param.name)].concat(),
        false => spelled(name),
    }
}

fn spelled(name: &Name) -> Bytes {
    match name {
        Name::Var(name) => name.clone(),
        Name::Positional(n) => n.to_string().into(),
        Name::Special(b) => vec![*b],
        Name::Element(name, subscript) => [&name[..], b"[", &written_all(subscript), b"]"].concat(),
        Name::Elements(name, every) => [&name[..], b"[", &[*every], b"]"].concat(),
    }
}

/// About how a word was written, for a message.
pub fn written_all(parts: &[Part]) -> Bytes {
    parts.iter().flat_map(written).collect()
}

fn written(part: &Part) -> Bytes {
    match part {
        Part::Lit(text) | Part::Quoted(text) | Part::Raw(text) => text.clone(),
        Part::Tilde(user) => [b"~", &user[..]].concat(),
        Part::Double(parts) => [&b"\""[..], &written_all(parts), b"\""].concat(),
        Part::Varying(text) => [&b"\""[..], &written_all(&text.parts), b"\""].concat(),
        Part::Param(param) if param.bare => [&b"$"[..], &spelled(&param.name)].concat(),
        Part::Param(param) => {
            let length = matches!(param.op, Op::Length);
            let sign: &[u8] = match param.indirect {
                true => b"${!",
                false if length => b"${#",
                false => b"${",
            };
            let operation = written_operation(&param.op);
            [sign, &spelled(&param.name), &operation, b"}"].concat()
        }
        Part::Command(_) | Part::Late { .. } => b"$(...)".to_vec(),
        Part::Unparsed { text, .. } => [&b"`"[..], text, b"`"].concat(),
        Part::Arith(parts) => [&b"$(("[..], &written_all(parts), b"))"].concat(),
        Part::Process { read, .. } => if *read { b"<(...)" } else { b">(...)" }.to_vec(),
        Part::Brace(Brace::List(list)) => {
            let words: Vec<_> = list.iter().map(|parts| written_all(parts)).collect();
            [&b"{"[..], &words.join(&b','), b"}"].concat()
        }
        Part::Brace(Brace::Numbers { source, .. } | Brace::Letters { source, .. }) => {
            source.clone()
        }
    }
}

/// The part of `${...}` after the name.
fn written_operation(op: &Op) -> Bytes {
    let twice = |b: u8, all: bool| vec![b; 1 + usize::from(all)];
    match op {
        Op::Value | Op::Length | Op::Keys => Vec::new(),
        Op::Test {
            colon,
            action,
            word,
        } => {
            let colon: &[u8] = if *colon { b":" } else { b"" };
            [colon, &[*action], &written_all(&word.0)].concat()
        }
        Op::Trim {
            suffix,
            longest,
            pattern,
        } => {
            let mut text = twice(if *suffix { b'%' } else { b'#' }, *longest);
            text.extend(written_all(&pattern.0));
            text
        }
        Op::Slice { offset, length } => {
            let mut text = [&b":"[..], &written_all(offset)].concat();
            if let Some(length) = length {
                text.push(b':');
                text.extend(written_all(length));
            }
            text
        }
        Op::Replace {
            place,
            pattern,
            text,
        } => {
            let sign: &[u8] = match place {
                Place::First => b"/",
                Place::Every => b"//",
                Place::Start => b"/#",
                Place::End => b"/%",
            };
            let (pattern, text) = (written_all(&pattern.0), written_all(&text.0));
            let between: &[u8] = if text.is_empty() { b"" } else { b"/" };
            [sign, &pattern, between, &text].concat()
        }
        Op::Case {
            letter,
            all,
            pattern,
        } => {
            let mut text = twice(*letter, *all);
            text.extend(written_all(&pattern.0));
            text
        }
        Op::Transform(letter) => [b"@", &letter[..]].concat(),
        Op::Names(every) => vec![*every],
        Op::Bad(text) | Op::Failed(text) => text.clone(),
    }
}

/// The words of the command that `"${array[@]@A}"` or `"${@@A}"` made.
fn command_words(command: Bytes, separators: &[u8]) -> Vec<Bytes> {
    let mut words = vec![Vec::new()];
    let (mut quote, mut depth) = (None, 0);
    let mut escaped = false;
    for b in command {
        let plain = !std::mem::take(&mut escaped);
        match (b, quote) {
            _ if !plain => {}
            (b'\\', None | Some(b'"')) => escaped = true,
            (_, Some(end)) if b == end => quote = None,
            (_, Some(_)) => {}
            (b'\'' | b'"', None) => quote = Some(b),
            (b'(', None) => depth += 1,
            (b')', None) => depth -= 1,
            _ if depth == 0 && separators.contains(&b) => {
                words.push(Vec::new());
                continue;
            }
            _ => {}
        }
        words.last_mut().into_iter().for_each(|word| word.push(b));
    }
    words
}
