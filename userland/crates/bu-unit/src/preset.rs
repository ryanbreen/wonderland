//! What a system enables by default, by systemd.preset(5).
use crate::{Name, Units};
use std::{collections::BTreeMap, path::PathBuf};

/// What the files say of one unit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    /// With the instances of a template, if some are named.
    Enable(Vec<String>),
    Disable,
    Ignore,
}

impl Rule {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Enable(_) => "enabled",
            Self::Disable => "disabled",
            Self::Ignore => "ignored",
        }
    }
}

/// How much of the rules `systemctl preset` follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Full,
    EnableOnly,
    DisableOnly,
}

/// The lines of all files. The first that fits a name decides.
pub struct Presets(Vec<(bu_glob::Pattern, String, Rule)>);

impl Presets {
    pub fn rule(&self, name: &Name) -> Rule {
        let template = name.template();
        for (pattern, text, rule) in &self.0 {
            if pattern.matches(name.as_str().as_bytes()) {
                return rule.clone();
            }
            // A line for a template with instances is one for each of them.
            let of = template.as_ref().is_some_and(|t| t.as_str() == text);
            match (rule, name.instance()) {
                (Rule::Enable(named), Some(own)) if of && named.iter().any(|one| one == own) => {
                    return rule.clone()
                }
                _ => {}
            }
        }
        Rule::Enable(Vec::new())
    }
}

/// A line that says something, or None.
fn line(text: &str) -> Option<(String, Rule)> {
    let (verb, rest) = text.split_once(|c: char| c.is_ascii_whitespace())?;
    let rest = rest.trim();
    // Only `enable` takes more than one word after it.
    let mut words = rest.split_ascii_whitespace();
    let unit = if verb == "enable" {
        words.next()?
    } else {
        rest
    };
    let named: Vec<_> = words.map(str::to_owned).collect();
    let rule = match verb {
        "enable" => {
            let template = Name::new(unit).is_some_and(|name| name.is_template());
            (named.is_empty() || template).then_some(Rule::Enable(named))?
        }
        "disable" => Rule::Disable,
        "ignore" => Rule::Ignore,
        _ => return None,
    };
    Some((unit.into(), rule))
}

impl Units {
    /// The rules of all files, in the order of the names of the files.
    pub fn presets(&self) -> Presets {
        let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
        for dir in &self.presets {
            for name in self.names(dir) {
                if name.ends_with(".preset") && !name.starts_with('.') {
                    let path = dir.join(&name);
                    files.entry(name).or_insert(path);
                }
            }
        }
        let mut rules = Vec::new();
        for path in files.values() {
            // A link to /dev/null, or one that leads nowhere, hides the file of a package.
            let Ok(text) = self.contents(path) else {
                continue;
            };
            for (n, text) in String::from_utf8_lossy(&text).lines().enumerate() {
                let text = text.trim();
                if text.is_empty() || text.starts_with(['#', ';']) {
                    continue;
                }
                match line(text) {
                    Some((unit, rule)) => {
                        let pattern =
                            bu_glob::Pattern::plain(unit.as_bytes(), bu_glob::Charset::Utf8);
                        rules.push((pattern, unit, rule));
                    }
                    None => self.note(format!(
                        "{}:{}: Couldn't parse line '{text}'. Ignoring.",
                        self.shown(path).display(),
                        n + 1
                    )),
                }
            }
        }
        Presets(rules)
    }
}
