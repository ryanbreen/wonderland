//! autocmd_add(), autocmd_delete(), and autocmd_get(): Vim's reference manual, builtin.txt.
use super::{event, listed, Action, Auto, EVENTS, NEVER, NO_GROUP};
use crate::{
    editing::{dictionary, item},
    value::Value,
    Editor, Result,
};
use Value::{Number, Text};

const TEXTS: &str = "E777: String or List expected";
const TEXT: &str = "E928: String required";
const NO_EVENT: &str = "E216: No such event:";
const NO_FILE: &str = "E680:";

/// The texts of an item that is one text or a list of them. What is before one that is no text
/// is used, as measured.
fn texts(value: &Value) -> Result<(Vec<Vec<u8>>, Result<()>)> {
    match value {
        Text(text) => Ok((vec![text.clone()], Ok(()))),
        Value::List(list) => {
            let mut all = Vec::new();
            for value in list.items.borrow().iter() {
                let Text(text) = value else {
                    return Ok((all, Err(TEXT)));
                };
                all.push(text.clone());
            }
            Ok((all, Ok(())))
        }
        _ => Err(TEXTS),
    }
}

/// Which commands an item of a list is for.
struct Chosen {
    group: Vec<u8>,
    /// None for all of them.
    events: Option<Vec<&'static str>>,
    patterns: Vec<(Vec<u8>, Option<usize>)>,
    /// Whether it says a pattern or the number of a buffer.
    some: bool,
    after: Result<()>,
}

impl Chosen {
    fn has(&self, auto: &Auto) -> bool {
        let fits = |(pattern, file): &(Vec<u8>, Option<usize>)| match file {
            Some(_) => auto.file == *file,
            None => auto.file.is_none() && auto.pattern == *pattern,
        };
        auto.group == self.group
            && self
                .events
                .as_ref()
                .is_none_or(|events| events.contains(&auto.event))
            && (!self.some || self.patterns.iter().any(fits))
    }
}

/// The name that autocmd_get() gives. Measured: this event has the shorter of its two.
fn shown_as(event: &str) -> &str {
    match event {
        "BufWritePre" => "BufWrite",
        event => event,
    }
}

impl Editor {
    fn known_group(&mut self, name: &[u8]) -> Result<()> {
        match name.is_empty() || self.events.groups.iter().any(|group| group == name) {
            true => Ok(()),
            false => Err(self.blame(&[b"\"", name, b"\""].concat(), NO_GROUP)),
        }
    }
    fn chosen_autos(&mut self, wanted: &Value, adds: bool) -> Result<Chosen> {
        let group = item(wanted, "group").map_or(Ok(Vec::new()), |group| group.text())?;
        if !adds {
            self.known_group(&group)?;
        } else if !group.is_empty() && !self.events.groups.contains(&group) {
            self.events.groups.push(group.clone());
        }
        let mut chosen = Chosen {
            group,
            events: None,
            patterns: Vec::new(),
            some: false,
            after: Ok(()),
        };
        if let Some(names) = item(wanted, "event") {
            let (names, after) = texts(&names)?;
            chosen.after = after;
            if adds || names != [b"*"] {
                let mut events = Vec::new();
                for name in names {
                    events.push(event(&name).ok_or_else(|| self.blame(&name, NO_EVENT))?);
                }
                chosen.events = Some(events);
            }
        }
        if let Some(number) = item(wanted, "bufnr") {
            let number = number.number()?;
            let file = usize::try_from(number)
                .ok()
                .filter(|file| self.name_of(*file).is_some());
            let pattern = format!("<buffer={number}>").into_bytes();
            let Some(file) = file else {
                let what = format!("<buffer={number}>: invalid buffer number");
                return Err(self.blame(what.as_bytes(), NO_FILE));
            };
            chosen.some = true;
            chosen.patterns.push((pattern, Some(file)));
        } else if let Some(patterns) = item(wanted, "pattern") {
            let (patterns, after) = texts(&patterns)?;
            chosen.some = true;
            for pattern in patterns {
                for pattern in listed(&pattern)? {
                    if !pattern.is_empty() {
                        chosen.patterns.push((pattern, None));
                    }
                }
            }
            chosen.after = chosen.after.and(after);
        }
        Ok(chosen)
    }

    pub(crate) fn on_events(
        &mut self,
        name: &[u8],
        given: &[Value],
        _: &mut dyn std::io::Write,
    ) -> Result<Option<Value>> {
        Ok(Some(match name {
            b"autocmd_add" | b"autocmd_delete" => {
                let Value::List(list) = &given[0] else {
                    return Ok(None);
                };
                let all = list.items.borrow().clone();
                for wanted in all.iter().filter(|wanted| matches!(wanted, Value::Dict(_))) {
                    match name {
                        b"autocmd_add" => self.add_auto(wanted)?,
                        _ => self.delete_auto(wanted)?,
                    }
                }
                Value::from_truth(true)
            }
            b"autocmd_get" => self.autos_known(given.first())?,
            _ => return Ok(None),
        }))
    }
    fn add_auto(&mut self, wanted: &Value) -> Result<()> {
        let chosen = self.chosen_autos(wanted, true)?;
        let truth =
            |name| item(wanted, name).map_or(Ok(false), |value| value.number().map(|n| n != 0));
        let (once, nested, replaces) = (truth("once")?, truth("nested")?, truth("replace")?);
        if replaces && chosen.events.is_some() && chosen.some {
            self.events.list.retain(|auto| !chosen.has(auto));
        }
        let command = item(wanted, "cmd").map_or(Ok(Vec::new()), |command| command.text())?;
        if !command.is_empty() {
            let from = self.sources.last().and_then(|source| source.file.clone());
            let row = self.sources.last().map_or(0, |source| source.row);
            for &event in chosen.events.iter().flatten() {
                for (pattern, file) in &chosen.patterns {
                    let expands = matches!(pattern[..], [b'~' | b'$', ..]);
                    self.events.list.push(Auto {
                        group: chosen.group.clone(),
                        event,
                        pattern: match expands {
                            true => crate::files::expanded(pattern),
                            false => pattern.clone(),
                        },
                        file: *file,
                        once,
                        nested,
                        from: from.clone(),
                        row,
                        script: self.script,
                        action: Action::Command(command.clone()),
                    });
                }
            }
        }
        chosen.after
    }
    fn delete_auto(&mut self, wanted: &Value) -> Result<()> {
        let chosen = self.chosen_autos(wanted, false)?;
        let alone = chosen.events.is_none()
            && !chosen.some
            && item(wanted, "event").is_none()
            && item(wanted, "cmd").is_none();
        if alone && chosen.group.is_empty() {
            return Ok(());
        }
        self.events.list.retain(|auto| !chosen.has(auto));
        if alone {
            self.events.groups.retain(|group| *group != chosen.group);
        }
        chosen.after
    }
    fn autos_known(&mut self, wanted: Option<&Value>) -> Result<Value> {
        let part = |name| wanted.and_then(|wanted| item(wanted, name));
        let group = part("group").map(|group| group.text()).transpose()?;
        if let Some(group) = &group {
            self.known_group(group)?;
        }
        let kind = part("event").map(|event| event.text()).transpose()?;
        let kind = match kind.filter(|kind| kind != b"*") {
            Some(kind) => Some(event(&kind).ok_or_else(|| self.blame(&kind, NO_EVENT))?),
            None => None,
        };
        let pattern = part("pattern").map(|pattern| pattern.text()).transpose()?;
        let mut found = Vec::new();
        for event in EVENTS.iter().map(|(event, _)| event).chain(NEVER) {
            for auto in self.events.list.iter().filter(|auto| auto.event == *event) {
                let Action::Command(command) = &auto.action else {
                    continue;
                };
                let shown = match auto.file {
                    Some(file) => format!("<buffer={file}>").into_bytes(),
                    None => auto.pattern.clone(),
                };
                let fits = group.as_ref().is_none_or(|group| *group == auto.group)
                    && kind.is_none_or(|kind| kind == *event)
                    && pattern.as_ref().is_none_or(|pattern| *pattern == shown);
                if !fits {
                    continue;
                }
                let mut parts = vec![
                    ("group", Text(auto.group.clone())),
                    ("event", Text(shown_as(event).into())),
                    ("pattern", Text(shown)),
                    ("cmd", Text(command.clone())),
                    ("once", Value::from_truth(auto.once)),
                    ("nested", Value::from_truth(auto.nested)),
                ];
                parts.extend(auto.file.map(|file| ("bufnr", Number(file as i64))));
                found.push(dictionary(parts));
            }
        }
        Ok(found.into())
    }
}
