//! Whether units start with the system, by the table of `is-enabled` in systemctl(1).
use crate::{Entry, Found, Name, Place, Problem, Rule, Units, NULL};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Enabled,
    EnabledRuntime,
    Linked,
    LinkedRuntime,
    Alias,
    Masked,
    MaskedRuntime,
    Static,
    Indirect,
    Disabled,
    Generated,
    Transient,
    Bad,
    NotFound,
}

impl State {
    pub fn name(self) -> &'static str {
        match self {
            Self::Enabled => "enabled",
            Self::EnabledRuntime => "enabled-runtime",
            Self::Linked => "linked",
            Self::LinkedRuntime => "linked-runtime",
            Self::Alias => "alias",
            Self::Masked => "masked",
            Self::MaskedRuntime => "masked-runtime",
            Self::Static => "static",
            Self::Indirect => "indirect",
            Self::Disabled => "disabled",
            Self::Generated => "generated",
            Self::Transient => "transient",
            Self::Bad => "bad",
            Self::NotFound => "not-found",
        }
    }
    /// Whether a preset can say something else.
    fn can_change(self) -> bool {
        !matches!(
            self,
            Self::Static | Self::Alias | Self::Generated | Self::Transient
        )
    }
}

/// The links that enable units. `true` stands for one that lasts.
#[derive(Default)]
pub(crate) struct Links {
    /// In folders as `multi-user.target.wants`, by the name of the link.
    wants: HashMap<String, bool>,
    /// The instances of a template that have such a link.
    instances: HashMap<String, Vec<(String, bool)>>,
    /// Other names, by the name that they lead to.
    aliases: HashMap<String, Vec<(String, bool)>>,
}

impl Units {
    pub(crate) fn links(&self) -> Links {
        let mut links = Links::default();
        // What a link to /dev/null takes away in the weaker folder.
        let mut away = HashSet::new();
        for (dir, place) in &self.linked {
            // $SYSTEMD_UNIT_PATH can leave it out.
            if !self.is_folder(dir) {
                continue;
            }
            let lasts = *place == Place::Config;
            for name in self.names(dir) {
                let path = dir.join(&name);
                if hooks(&name) {
                    let of = name;
                    for name in self.names(&path) {
                        let Some(name) = Name::new(&name) else {
                            continue;
                        };
                        let Ok(to) = self.target(&path, &path.join(name.as_str())) else {
                            continue;
                        };
                        let key = (of.clone(), name.to_string());
                        if to == Path::new(NULL) {
                            away.insert(key);
                            continue;
                        }
                        if away.contains(&key) {
                            continue;
                        }
                        if let (Some(template), Some(own)) = (name.template(), name.instance()) {
                            let list = links.instances.entry(template.to_string()).or_default();
                            list.push((own.into(), lasts));
                        }
                        *links.wants.entry(name.to_string()).or_default() |= lasts;
                    }
                } else if Name::new(&name).is_some() {
                    let to = self.target(dir, &path).ok();
                    let to = to.filter(|to| to.parent().is_some_and(|dir| self.is_folder(dir)));
                    let to = to.and_then(|to| Some(to.file_name()?.to_str()?.to_owned()));
                    if let Some(to) = to.filter(|to| *to != name) {
                        links.aliases.entry(to).or_default().push((name, lasts));
                    }
                }
            }
        }
        links
    }

    pub fn state(&self, name: &Name) -> Result<State, Problem> {
        self.state_by(name, &self.links())
    }

    fn state_by(&self, name: &Name, links: &Links) -> Result<State, Problem> {
        let own = self.entry(name)?;
        if let Some((Entry::Null, _, place)) = own {
            let lasts = place != Place::Runtime;
            return Ok(if lasts {
                State::Masked
            } else {
                State::MaskedRuntime
            });
        }
        let alias = matches!(own, Some((Entry::Inside(_), ..))) && name.instance().is_none();
        let found = match self.find(name, false) {
            Err(Problem::Missing(name)) => {
                return Ok(match self.also.contains(&name) {
                    true if alias => State::Alias,
                    true => State::Static,
                    false => State::NotFound,
                });
            }
            Err(Problem::Masked(_)) if alias => return Ok(State::Alias),
            Err(Problem::Masked(_)) => return Ok(State::Masked),
            found => found?,
        };
        if alias {
            return Ok(State::Alias);
        }
        match found.place {
            Place::Transient => return Ok(State::Transient),
            Place::Generated => return Ok(State::Generated),
            _ => {}
        }
        self.enabled(&found, links)
    }

    fn enabled(&self, unit: &Found, links: &Links) -> Result<State, Problem> {
        let name = unit.name.as_str();
        let install = self.install(unit)?;
        let own: Vec<_> = install
            .alias
            .iter()
            .filter_map(|alias| self.expand(alias, &unit.name).ok())
            .collect();
        let default = install.instance.as_deref();
        let none = Vec::new();
        let instances = links.instances.get(name).unwrap_or(&none);
        let aliases = links.aliases.get(name).unwrap_or(&none);
        let mut lasting = links.wants.get(name).copied();
        let mut join = |lasts: bool| lasting = Some(lasting.unwrap_or(false) | lasts);
        for (instance, lasts) in instances {
            if Some(&**instance) == default {
                join(*lasts);
            }
        }
        for (alias, lasts) in aliases {
            if own.contains(alias) {
                join(*lasts);
            }
        }
        Ok(match lasting {
            Some(true) => State::Enabled,
            Some(false) => State::EnabledRuntime,
            None if unit.linked && unit.place == Place::Runtime => State::LinkedRuntime,
            None if unit.linked => State::Linked,
            None if !instances.is_empty() || !aliases.is_empty() => State::Indirect,
            None if install.links() => State::Disabled,
            None if !install.also.is_empty() => State::Indirect,
            None => State::Static,
        })
    }

    /// All units with their states and presets, by type and name.
    pub fn list(&self, wanted: impl Fn(&str) -> bool) -> Vec<(Name, State, Option<Rule>)> {
        let links = self.links();
        let presets = self.presets();
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for folder in &self.folders {
            for name in self.names(&folder.path) {
                let Some(name) = Name::new(&name) else {
                    continue;
                };
                let path = folder.path.join(name.as_str());
                if !self.metadata(&path).is_ok_and(|data| !data.is_dir()) {
                    continue;
                }
                if !wanted(name.as_str()) || !seen.insert(name.clone()) {
                    continue;
                }
                let state = match self.state_by(&name, &links) {
                    Ok(State::NotFound) | Err(_) => State::Bad,
                    Ok(state) => state,
                };
                let rule = state.can_change().then(|| presets.rule(&name));
                found.push((name, state, rule));
            }
        }
        found.sort_by(|(a, ..), (b, ..)| (a.kind(), a).cmp(&(b.kind(), b)));
        found
    }
}

/// Whether a folder holds the links that one unit has to others.
pub(crate) fn hooks(name: &str) -> bool {
    [".wants", ".requires", ".upholds"]
        .iter()
        .any(|end| name.ends_with(end))
}
