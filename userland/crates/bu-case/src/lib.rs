//! The suite of a command as it is on disk: the cases in `manifest.json`, the files that
//! they start with in `fixtures`, and what the reference wrote in `golden`. breplay and
//! bcapture both read it here, and a field that this format lacks is an error, not ignored.
#![forbid(unsafe_code)]

mod fixture;
mod fuzz;
mod golden;
pub mod renamed;
pub use bu_json as json;
mod steps;
mod tree;
pub use fuzz::{damaged, Fuzz, Rationed};
pub use steps::{Script, Step};

pub use fixture::Fixture;
pub use golden::{expand_versions, first_difference, normalize_stderr, Goldens, MAX_OUTPUT};

use json::Json;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::time::Duration;

pub struct Suite {
    pub program: String,
    pub binary: String,
    pub cases: Vec<Case>,
}

pub struct Case {
    pub id: String,
    pub source: String,
    pub argv: Vec<OsString>,
    pub fixture: Option<String>,
    pub env: BTreeMap<String, OsString>,
    pub timeout: Duration,
    /// Whether the case names that limit itself. It says something of the command then.
    pub own_timeout: bool,
    pub stdout: Stdout,
    pub script: Option<Script>,
    pub tree: BTreeMap<std::path::PathBuf, bool>,
    pub cross_decode: bool,
    pub fuzz: Option<Fuzz>,
}

#[derive(Clone, Copy)]
pub enum Stdout {
    Capture,
    Prefix(usize),
    Closed,
}

/// Whether this can name a case or a fixture, and so its files: words of lowercase
/// letters and digits, with one hyphen between two.
pub fn identifier(value: &str) -> bool {
    let word = |word: &str| {
        !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    value.split('-').all(word)
}

/// Cargo package stems can also separate words with underscores.
/// Cases and fixture names continue to use identifier().
pub fn package_name(value: &str) -> bool {
    value.split('_').all(identifier)
}

impl Suite {
    /// Read a `manifest.json`. An error names the case and the field, or the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut fields = Fields::new(Json::parse(text)?)?;
        match fields.integer("format")? {
            Some(1) => {}
            Some(other) => return Err(format!("format {other}, where there is only 1")),
            None => return Err("no format".into()),
        }
        let mut package = |key: &str| {
            let name = fields.required_string(key)?;
            if !package_name(&name) {
                return Err(format!("{key} {name:?} is not the name of a package"));
            }
            Ok(name)
        };
        let (program, binary) = (package("program")?, package("binary")?);
        fields.string("provenance")?;
        let rows = fields.array("cases")?;
        fields.finish()?;
        if rows.is_empty() {
            return Err("no cases".into());
        }
        let mut cases = Vec::new();
        // A row with `fuzz` stands for many cases. Its own ID names their input, and theirs
        // name their goldens, so neither may be there twice.
        let (mut rows_seen, mut ids) = (BTreeSet::new(), BTreeSet::new());
        for (index, row) in rows.into_iter().enumerate() {
            let number = index + 1;
            let mut fields = Fields::new(row).map_err(|e| format!("case {number}: {e}"))?;
            let id = fields
                .required_string("id")
                .map_err(|e| format!("case {number}: {e}"))?;
            let made = Case::parse(&id, fields).map_err(|e| format!("case {id}: {e}"))?;
            let twice = |name: &str| format!("case {number}: the ID {name} is there twice");
            for case in &made {
                if !ids.insert(case.id.clone()) {
                    return Err(twice(&case.id));
                }
            }
            if let Some(row) = rows_seen.replace(id) {
                return Err(twice(&row));
            }
            cases.extend(made);
        }
        Ok(Self { program, binary, cases })
    }
}

impl Case {
    /// Read the fields after the ID. One with `fuzz` stands for as many cases as that says.
    fn parse(id: &str, mut fields: Fields) -> Result<Vec<Self>, String> {
        if !identifier(id) {
            return Err("an ID is lowercase words and numbers, joined by hyphens".into());
        }
        let source = fields.required_string("source")?;
        if !matches!(source.as_str(), "gnu" | "manual") {
            return Err(format!("source {source:?} is neither gnu nor manual"));
        }
        let argv = fields.array("argv")?;
        let argv = argv.into_iter().map(|word| native("argv", word));
        let argv = argv.collect::<Result<Vec<_>, _>>()?;
        let fixture = fields.string("fixture")?;
        if let Some(name) = fixture.as_ref().filter(|name| !identifier(name)) {
            return Err(format!("fixture {name:?} is not a name of a fixture"));
        }
        let env = match fields.0.remove("env") {
            None => BTreeMap::new(),
            Some(value) => variables(value)?,
        };
        let limit = fields.integer("timeout_ms")?;
        let own_timeout = limit.is_some();
        let timeout = match limit {
            None => 5_000,
            Some(limit @ 1..=60_000) => limit,
            Some(other) => return Err(format!("timeout_ms {other} is not in 1..=60000")),
        };
        let prefix = fields.integer("stdout_prefix_bytes")?;
        let stdout = match (prefix, fields.boolean("stdout_closed")?) {
            (None, false) => Stdout::Capture,
            (None, true) => Stdout::Closed,
            (Some(_), true) => return Err("both stdout_prefix_bytes and stdout_closed".into()),
            (Some(count), false) => match usize::try_from(count) {
                Ok(count @ 1..=MAX_OUTPUT) => Stdout::Prefix(count),
                _ => return Err(format!("stdout_prefix_bytes {count} is not in 1..={MAX_OUTPUT}")),
            },
        };
        let script = fields.0.remove("steps").map(Script::parse);
        let script = script.transpose().map_err(|e| format!("steps: {e}"))?;
        let tree = tree::parse(&mut fields).map_err(|e| format!("tree: {e}"))?;
        let cross_decode = fields.boolean("cross_decode")?;
        let fuzz = fields.0.remove("fuzz").map(Fuzz::parse);
        let fuzz = fuzz.transpose().map_err(|e| format!("fuzz: {e}"))?;
        fields.finish()?;

        let captured = matches!(stdout, Stdout::Capture);
        if script.is_some() {
            if !captured {
                return Err("steps with another standard output than their terminal".into());
            }
            if let Some(name) = ["BTEST_TERMINAL", "BTEST_KMSG"].iter().find(|name| env.contains_key(**name)) {
                return Err(format!("steps with {name}"));
            }
        }
        if cross_decode && (source != "gnu" || !captured || !tree.is_empty() || script.is_some()) {
            return Err("cross_decode needs source gnu and all of stdout, without tree or steps".into());
        }
        let Some(fuzz) = fuzz else {
            let id = id.to_string();
            let timeout = Duration::from_millis(timeout);
            return Ok(vec![Self {
                id, source, argv, fixture, env, timeout, own_timeout, stdout, script, tree, cross_decode, fuzz,
            }]);
        };
        if script.is_some() || cross_decode || !captured {
            return Err("fuzz needs all of stdout, without steps or cross_decode".into());
        }
        if let Some(name) = env.keys().find(|name| name.starts_with("BTEST_")) {
            return Err(format!("fuzz with {name}"));
        }
        let made = (0..fuzz.count).map(|number| Self {
            id: format!("{id}-{number}"),
            source: source.clone(),
            argv: argv.clone(),
            fixture: fixture.clone(),
            env: env.clone(),
            timeout: Duration::from_millis(timeout),
            own_timeout,
            stdout,
            script: None,
            tree: tree.clone(),
            cross_decode,
            fuzz: Some(fuzz.at(number)),
        });
        Ok(made.collect())
    }

    pub fn input_id(&self) -> &str {
        if self.fuzz.is_some() {
            self.id.rsplit_once('-').unwrap().0
        } else {
            &self.id
        }
    }
}

fn variables(value: Json) -> Result<BTreeMap<String, OsString>, String> {
    let Json::Object(map) = value else {
        return Err("env is not an object".into());
    };
    map.into_iter()
        .map(|(name, value)| {
            if name.is_empty() || name.contains(['=', '\0']) {
                return Err(format!("env has the name {name:?}"));
            }
            let value = native(&format!("env {name}"), value)?;
            Ok((name, value))
        })
        .collect()
}

/// The fields of an object that nobody has asked for yet. Whoever reads an object takes out
/// each field that it knows, and `finish` then finds a slip in the name of another.
struct Fields(BTreeMap<String, Json>);

impl Fields {
    fn new(value: Json) -> Result<Self, String> {
        match value {
            Json::Object(map) => Ok(Self(map)),
            other => Err(format!("expected an object, not {}", kind(&other))),
        }
    }

    fn take<T>(
        &mut self,
        key: &str,
        read: impl FnOnce(Json) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        self.0.remove(key).map(read).transpose()
    }

    fn native(&mut self, key: &str) -> Result<OsString, String> {
        self.take(key, |value| native(key, value))?
            .ok_or_else(|| format!("no {key}"))
    }

    fn required_string(&mut self, key: &str) -> Result<String, String> {
        self.string(key)?.ok_or_else(|| format!("no {key}"))
    }

    fn string(&mut self, key: &str) -> Result<Option<String>, String> {
        let text = self.take(key, |value| match value {
            Json::Null => Ok(None),
            value => any_text(key, value).map(Some),
        })?;
        Ok(text.flatten())
    }

    fn array(&mut self, key: &str) -> Result<Vec<Json>, String> {
        self.take(key, |value| match value {
            Json::Array(items) => Ok(items),
            other => Err(format!("{key} is {}, not an array", kind(&other))),
        })?
        .ok_or_else(|| format!("no {key}"))
    }

    fn integer(&mut self, key: &str) -> Result<Option<u64>, String> {
        self.take(key, |value| match value {
            // Only digits, so neither -0 nor 1e3, which others read as a fraction.
            Json::Number(digits) => digits.parse().map_err(|_| {
                format!("{key} is {digits}, not a whole number from 0 to {}", u64::MAX)
            }),
            other => Err(format!("{key} is {}, not a number", kind(&other))),
        })
    }

    fn boolean(&mut self, key: &str) -> Result<bool, String> {
        let value = self.take(key, |value| match value {
            Json::Bool(value) => Ok(value),
            other => Err(format!("{key} is {}, not true or false", kind(&other))),
        })?;
        Ok(value.unwrap_or(false))
    }

    fn finish(self) -> Result<(), String> {
        if self.0.is_empty() {
            return Ok(());
        }
        let names: Vec<_> = self.0.keys().map(|name| format!("{name:?}")).collect();
        Err(format!("unknown or misplaced: {}", names.join(", ")))
    }
}

fn kind(value: &Json) -> &'static str {
    match value {
        Json::Null => "null",
        Json::Bool(_) => "true or false",
        Json::Number(_) => "a number",
        Json::String(_) => "text",
        Json::Array(_) => "an array",
        Json::Object(_) => "an object",
    }
}

/// Text that can be an argument, the value of a variable, or a path.
fn as_string(key: &str, value: Json) -> Result<String, String> {
    let text = any_text(key, value)?;
    if text.contains('\0') {
        return Err(format!("{key} contains NUL"));
    }
    Ok(text)
}

fn any_text(key: &str, value: Json) -> Result<String, String> {
    match value {
        Json::String(text) => Ok(text),
        other => Err(format!("{key} is {}, not text", kind(&other))),
    }
}

// JSON strings remain literal. A single hex field represents native bytes.
fn native(key: &str, value: Json) -> Result<OsString, String> {
    if let Json::Object(map) = value {
        let mut fields = Fields(map);
        let bytes = fixture::decode_hex(&fields.required_string("hex")?)?;
        fields.finish()?;
        if bytes.contains(&0) {
            return Err(format!("{key} contains NUL"));
        }
        Ok(OsString::from_vec(bytes))
    } else {
        as_string(key, value).map(Into::into)
    }
}

#[test]
fn underscored_package_keeps_strict_case_ids() {
    let suite = r#"{"format":1,"program":"kbd_mode","binary":"kbd_mode","cases":[{"id":"set-mode","argv":[],"source":"manual"}]}"#;
    assert!(Suite::parse(suite).is_ok());
    for invalid in ["kbd__mode", "_mode", "kbd_", "../mode"] {
        assert!(Suite::parse(&suite.replace("kbd_mode", invalid)).is_err());
    }
    assert!(Suite::parse(&suite.replace("set-mode", "set_mode")).is_err());
}
