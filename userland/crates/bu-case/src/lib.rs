#![forbid(unsafe_code)]

mod fixture;
mod fuzz;
mod golden;
pub mod json;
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

/// Cargo package stems can also separate words with underscores.
/// Cases and fixture names continue to use identifier().
pub fn package_name(value: &str) -> bool {
    value.split('_').all(identifier)
}

impl Case {
    pub fn input_id(&self) -> &str {
        if self.fuzz.is_some() {
            self.id.rsplit_once('-').unwrap().0
        } else {
            &self.id
        }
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
