//! The functions of the script language for looks: what the groups are, what a word of the text
//! is, and the marks of matchadd(). Vim's reference manual, builtin.txt; what they answer to
//! what is not there is measured.
use super::{named, Color, Group, Match, ATTRIBUTES, FINE, KINDS};
use crate::{
    editing::{dictionary, item},
    settings::ListChars,
    texts::DICT,
    value::{Special, Value},
    Editor, Result,
};
use std::{collections::BTreeMap, io::Write};
use Value::{Number, Text};

const NO_GROUP: &str = "E28: No such highlight group name:";
const TAKEN: &str = "E801: ID already taken:";
/// The attributes as synIDattr() names them, where that is not the name :highlight has.
const OTHER_NAMES: [(&str, &str); 2] = [("inverse", "reverse"), ("strike", "strikethrough")];

/// A color as the functions say it.
fn color_text(color: Color) -> String {
    match color {
        Color::None => String::new(),
        Color::Fore => "fg".to_owned(),
        Color::Back => "bg".to_owned(),
        Color::Number(n) => n.to_string(),
    }
}
/// A place of matchaddpos(): a line, a column in it or 0 for all of it, and how many bytes.
fn place_of(value: &Value) -> Result<Option<Vec<usize>>> {
    let part = |value: &Value| value.number().map(|n| usize::try_from(n).unwrap_or(0));
    let place = match value {
        Value::List(list) => {
            let list = list.items.borrow();
            let mut all: Vec<usize> = list.iter().take(3).map(part).collect::<Result<_>>()?;
            if all.len() == 2 {
                all.push(1);
            }
            all
        }
        Number(_) => vec![part(value)?],
        _ => return Err("E290: List or number required"),
    };
    let fits = place.first().is_some_and(|row| *row > 0) && !place[1..].contains(&0);
    Ok(fits.then_some(place))
}

impl Editor {
    /// The numbers of the groups that are open at a place of the text, from 1, the one that it is
    /// in, or 0, and the part of the line.
    fn groups_at(&mut self, row: i64, col: i64) -> Option<(Vec<usize>, usize, crate::Span)> {
        self.ensure_colors();
        let place = usize::try_from(row).ok().zip(usize::try_from(col - 1).ok());
        let Some((row, col)) = place.filter(|(row, _)| *row <= self.buffer.len()) else {
            return None;
        };
        let name = self.colored()?;
        let (probe, spans) = self.buffer.open_at(name, row.checked_sub(1)?, col);
        let span = spans
            .iter()
            .find(|span| (span.from..span.to).contains(&(col as u32)));
        let mut stack: Vec<_> = probe.stack.into_iter().map(|at| at + 1).collect();
        let span = span.copied().unwrap_or_default();
        if stack.is_empty() && span.kind != 0 {
            stack.extend(self.group_of_kind(span.kind));
        }
        let last = match span.kind != 0 {
            true => stack.last().copied(),
            false => probe.group.map(|at| at + 1),
        };
        let last = last.unwrap_or(0);
        Some((stack, last, span))
    }
    fn group_of_kind(&self, kind: u8) -> Option<usize> {
        let known = KINDS.iter().find(|own| own.0 == kind).map(|own| own.1);
        let known = known.or_else(|| FINE.iter().find(|own| own.0 == kind).map(|own| own.1));
        let at = known.and_then(|name| self.colors.find(name.as_bytes()));
        at.map(|at| at + 1)
    }
    /// The group that others lead to with their links.
    fn followed(&self, mut at: usize) -> usize {
        for _ in 0..100 {
            match self.colors.groups[at].link {
                Some(link) => at = link,
                None => break,
            }
        }
        at
    }
    fn group_numbered(&self, number: &Value) -> Result<Option<usize>> {
        let at = usize::try_from(number.number()? - 1).ok();
        Ok(at.filter(|at| *at < self.colors.groups.len()))
    }
    /// What synIDattr() says of a group.
    fn trait_of(&self, group: &Group, what: &str, mode: &[u8]) -> Vec<u8> {
        let mode = match mode {
            [b'g' | b'G', ..] => 2,
            [b't' | b'T', ..] => 0,
            [b'c' | b'C', ..] => 1,
            _ if self.colors.all => 2,
            _ => usize::from(self.colors.count > 1),
        };
        let part = what.trim_end_matches('#');
        let color = |color, at: usize| match mode {
            2 => group.rgb[at].clone(),
            1 => color_text(color),
            _ => String::new(),
        };
        let text = match part {
            "name" => group.name.clone(),
            "fg" => color(group.fg, 0),
            "bg" => color(group.bg, 1),
            "sp" | "ul" => color(Color::None, 2),
            name => {
                let other = OTHER_NAMES.iter().find(|(own, _)| *own == name);
                let name = other.map_or(name, |(_, other)| other);
                let bit = ATTRIBUTES.iter().position(|own| *own == name);
                let on = bit.is_some_and(|bit| group.on[mode] & 1 << bit != 0);
                if on {
                    "1".to_owned()
                } else {
                    String::new()
                }
            }
        };
        text.into_bytes()
    }
    /// What hlget() says of a group.
    fn group_known(&self, at: usize, follow: bool) -> Value {
        // Measured: what a link leads to comes under the name of the link.
        let own = &self.colors.groups[at];
        let group = &self.colors.groups[if follow { self.followed(at) } else { at }];
        let mut items = vec![
            ("id", Number(at as i64 + 1)),
            ("name", Text(own.name.clone().into())),
        ];
        let truth = || Value::Special(Special::True);
        if let Some(link) = group.link {
            let to = self.colors.groups[link].name.clone();
            items.push(("linksto", Text(to.into())));
            return dictionary(items);
        }
        if group.is_empty() {
            items.push(("cleared", truth()));
            return dictionary(items);
        }
        for (name, on) in ["term", "cterm", "gui"].into_iter().zip(group.on) {
            if on != 0 {
                let words = named(on);
                let words = words
                    .split(',')
                    .map(|word| (word.as_bytes().to_vec(), truth()));
                items.push((name, words.collect::<BTreeMap<_, _>>().into()));
            }
        }
        let colors = [("ctermfg", group.fg), ("ctermbg", group.bg)];
        let colors = colors.map(|(name, color)| (name, color_text(color)));
        let more = ["guifg", "guibg", "guisp"]
            .into_iter()
            .zip(group.rgb.clone());
        for (name, text) in colors.into_iter().chain(more) {
            if !text.is_empty() {
                items.push((name, Text(text.into())));
            }
        }
        dictionary(items)
    }
    /// Give a group what hlset() has for it, with the commands that do the same. Returns whether
    /// there was one.
    fn set_group(&mut self, how: &Value) -> Result<bool> {
        if !matches!(how, Value::Dict(_)) {
            return Err(DICT);
        }
        let name = item(how, "name").map_or(Ok(Vec::new()), |name| name.text())?;
        let plain = |text: &[u8]| !text.is_empty() && text.iter().all(|b| b.is_ascii_graphic());
        if !plain(&name) {
            return Ok(false);
        }
        let on = |name: &str| item(how, name).map_or(Ok(false), |on| on.is_true());
        let (force, usual) = (on("force")?, on("default")?);
        let start = if usual { &b"default "[..] } else { b"" };
        let mut nobody = std::io::sink();
        if on("cleared")? {
            self.highlight(&[b"clear ", &name[..]].concat(), false, &mut nobody)?;
        }
        if let Some(to) = item(how, "linksto") {
            let to = to.text()?;
            if !plain(&to) {
                return Ok(false);
            }
            let line = [start, b"link ", &name, b" ", &to].concat();
            self.highlight(&line, force, &mut nobody)?;
        }
        let mut line = [start, &name].concat();
        let mut any = false;
        for key in ["term", "cterm", "gui"] {
            let Some(Value::Dict(words)) = item(how, key) else {
                continue;
            };
            let mut on = Vec::new();
            for (word, value) in words.items.borrow().iter() {
                if value.is_true()? && plain(word) {
                    on.push(word.clone());
                }
            }
            let on = if on.is_empty() {
                b"NONE".to_vec()
            } else {
                on.join(&b',')
            };
            line.extend([b" ", key.as_bytes(), b"=", &on].concat());
            any = true;
        }
        for key in ["ctermfg", "ctermbg", "ctermul", "guifg", "guibg", "guisp"] {
            let Some(value) = item(how, key) else {
                continue;
            };
            let value = value.text()?;
            if value.contains(&b'\'') {
                return Ok(false);
            }
            line.extend([b" ", key.as_bytes(), b"='", &value, b"'"].concat());
            any = true;
        }
        if any {
            self.highlight(&line, force, &mut nobody)?;
        }
        Ok(true)
    }

    /// Mark some places of the text. Returns the number of the mark.
    fn add_places(
        &mut self,
        group: &[u8],
        places: Vec<Vec<usize>>,
        priority: i64,
        id: Option<i64>,
    ) -> Result<i64> {
        self.ensure_colors();
        if self.colors.find(group).is_none() {
            return Err(self.blame(group, NO_GROUP));
        }
        let id = self.fresh_id(id)?;
        self.insert_match(Match {
            id,
            group: group.to_vec(),
            priority,
            pattern: Vec::new(),
            re: None,
            places,
            conceal: None,
        });
        Ok(id)
    }
    /// The number for a new mark: one that nobody has.
    pub(super) fn fresh_id(&mut self, id: Option<i64>) -> Result<i64> {
        let Some(id) = id else {
            self.colors.last_id = self.colors.last_id.max(999) + 1;
            return Ok(self.colors.last_id);
        };
        match self.matches.iter().any(|own| own.id == id) {
            true => Err(self.blame(id.to_string().as_bytes(), TAKEN)),
            false => Ok(id),
        }
    }
    pub(super) fn insert_match(&mut self, own: Match) {
        let at = self
            .matches
            .partition_point(|old| old.priority <= own.priority);
        self.matches.insert(at, own);
    }
    fn match_known(own: &Match) -> Value {
        let mut items = vec![
            ("group".to_owned(), Text(own.group.clone())),
            ("id".to_owned(), Number(own.id)),
            ("priority".to_owned(), Number(own.priority)),
        ];
        match own.re {
            Some(_) => items.push(("pattern".to_owned(), Text(own.pattern.clone()))),
            None => {
                let places = own.places.iter().enumerate();
                let places = places
                    .map(|(n, place)| (format!("pos{}", n + 1), crate::builtin::numbers(place)));
                items.extend(places);
            }
        }
        if let Some(sign) = own.conceal {
            items.push(("conceal".to_owned(), Text(sign.to_string().into_bytes())));
        }
        dictionary(items.iter().map(|(name, value)| (&name[..], value.clone())))
    }
    /// Let a new mark have the character that is shown for its text, if one was given.
    fn conceal_match(&mut self, id: i64, how: Option<&Value>) -> Result<()> {
        if let Some(sign) = how.and_then(|how| item(how, "conceal")) {
            let sign = sign.text()?;
            let sign = String::from_utf8_lossy(&sign).chars().next();
            let own = self.matches.iter_mut().find(|own| own.id == id);
            own.into_iter().for_each(|own| own.conceal = sign);
        }
        Ok(())
    }
    /// Put the marks of getmatches() back.
    fn set_matches(&mut self, list: &Value) -> Result<i64> {
        let Value::List(list) = list else {
            return Err("E1211: List required for argument 1");
        };
        let list = list.items.borrow().clone();
        for own in &list {
            let whole = matches!(own, Value::Dict(_))
                && ["group", "id", "priority"]
                    .iter()
                    .all(|name| item(own, name).is_some())
                && (item(own, "pattern").is_some() || item(own, "pos1").is_some());
            if !whole {
                return Err("E474: Invalid argument");
            }
        }
        self.matches.clear();
        for own in &list {
            let part = |name: &str| item(own, name).unwrap_or(Number(0));
            let (group, id) = (part("group").text()?, part("id").number()?);
            let priority = part("priority").number()?;
            if let Some(pattern) = item(own, "pattern") {
                self.add_match(&group, &pattern.text()?, priority, Some(id))?;
                self.conceal_match(id, Some(own))?;
                continue;
            }
            let mut places = Vec::new();
            while let Some(place) = item(own, &format!("pos{}", places.len() + 1)) {
                match place_of(&place)? {
                    Some(place) => places.push(place),
                    None => break,
                }
            }
            self.add_places(&group, places, priority, Some(id))?;
            self.conceal_match(id, Some(own))?;
        }
        Ok(0)
    }

    /// The functions of this file.
    pub(crate) fn on_looks(
        &mut self,
        name: &[u8],
        given: &[Value],
        out: &mut dyn Write,
    ) -> Result<Option<Value>> {
        let at = |at: usize, usual: i64| given.get(at).map_or(Ok(usual), Value::number);
        // The last argument can name another window for these.
        let window = match name {
            b"matchadd" | b"matchaddpos" => given.get(4).and_then(|how| item(how, "window")),
            b"getmatches" | b"clearmatches" => given.first().cloned(),
            b"matchdelete" | b"setmatches" => given.get(1).cloned(),
            _ => None,
        };
        if let Some(window) = window.filter(|window| window.number() != Ok(0)) {
            let Some(shape) = self.window_named(&window, out)? else {
                return Err("E957: Invalid window number");
            };
            let count = match name {
                b"matchadd" | b"matchaddpos" => 4,
                b"matchdelete" | b"setmatches" => 1,
                _ => 0,
            };
            let run = |editor: &mut Self, out: &mut dyn Write| {
                let made = editor.on_looks(name, &given[..count], out)?;
                if let (4, Some(Number(id))) = (count, &made) {
                    editor.conceal_match(*id, given.get(4))?;
                }
                Ok(made)
            };
            return self.in_window_do(&shape, out, run);
        }
        Ok(Some(match name {
            b"hlID" | b"highlightID" => {
                self.ensure_colors();
                let found = self.colors.find(&given[0].text()?);
                Number(found.map_or(0, |at| at as i64 + 1))
            }
            b"synIDtrans" => {
                self.ensure_colors();
                let group = self.group_numbered(&given[0])?;
                Number(group.map_or(0, |at| self.followed(at) as i64 + 1))
            }
            b"synIDattr" => {
                self.ensure_colors();
                let what = String::from_utf8_lossy(&given[1].text()?).to_ascii_lowercase();
                let mode = given.get(2).map_or(Ok(Vec::new()), Value::text)?;
                let group = self.group_numbered(&given[0])?;
                Text(group.map_or(Vec::new(), |at| {
                    self.trait_of(&self.colors.groups[at], &what, &mode)
                }))
            }
            b"synID" => {
                let (row, col) = (given[0].number()?, given[1].number()?);
                let shown = given[2].is_true()?;
                let found = self.groups_at(row, col);
                let group = found.map(|(_, last, span)| match shown && span.kind == 0 {
                    true => span.group as usize,
                    false => last,
                });
                Number(group.unwrap_or(0) as i64)
            }
            b"synstack" => {
                let (row, col) = (given[0].number()?, given[1].number()?);
                let found = self.groups_at(row, col);
                let stack = found.map(|(stack, ..)| stack).unwrap_or_default();
                let stack = stack.into_iter().map(|group| Number(group as i64));
                stack.collect::<Vec<_>>().into()
            }
            b"synconcealed" => {
                let (row, col) = (given[0].number()?, given[1].number()?);
                let level = self.num("conceallevel");
                let found = self.groups_at(row, col).map(|found| found.2);
                let found = found.filter(|span| span.hide > 0 && level > 0);
                let sign = found.as_ref().and_then(|found| char::from_u32(found.sign));
                let sign = sign.filter(|sign| *sign != '\0');
                let sign = sign.or_else(|| {
                    let chars = ListChars::parse(self.value("listchars"));
                    let own = chars.and_then(|chars| chars.conceal).unwrap_or(' ');
                    (level == 1 && found.is_some()).then_some(own)
                });
                let sign = sign.filter(|_| level < 3);
                let text = sign.map(|sign| sign.to_string()).unwrap_or_default();
                let number = found.as_ref().map_or(0, |found| found.hide);
                vec![
                    Number(found.is_some().into()),
                    Text(text.into_bytes()),
                    Number(number.into()),
                ]
                .into()
            }
            b"hlget" => {
                self.ensure_colors();
                let follow = given.get(1).map_or(Ok(false), Value::is_true)?;
                match given.first() {
                    None => {
                        let all = 0..self.colors.groups.len();
                        all.map(|at| self.group_known(at, follow))
                            .collect::<Vec<_>>()
                            .into()
                    }
                    Some(name) => {
                        let found = self.colors.find(&name.text()?);
                        let known = found.map(|at| self.group_known(at, follow));
                        known.into_iter().collect::<Vec<_>>().into()
                    }
                }
            }
            b"hlset" => {
                self.ensure_colors();
                let Value::List(list) = &given[0] else {
                    return Err("E1211: List required for argument 1");
                };
                let mut result = 0;
                for how in list.items.borrow().clone() {
                    if !self.set_group(&how)? {
                        result = -1;
                        break;
                    }
                }
                Number(result)
            }
            b"clearmatches" => {
                self.matches.clear();
                Number(0)
            }
            b"getmatches" => {
                let known = self.matches.iter().map(Self::match_known);
                known.collect::<Vec<_>>().into()
            }
            b"setmatches" => Number(self.set_matches(&given[0])?),
            b"matcharg" => {
                let id = given[0].number()?;
                if !(1..=3).contains(&id) {
                    return Ok(Some(Vec::new().into()));
                }
                let own = self.matches.iter().find(|own| own.id == id);
                let pair = own.map(|own| (own.group.clone(), own.pattern.clone()));
                let (group, pattern) = pair.unwrap_or_default();
                vec![Text(group), Text(pattern)].into()
            }
            b"matchdelete" => {
                let (id, before) = (given[0].number()?, self.matches.len());
                self.matches.retain(|own| own.id != id);
                if self.matches.len() == before {
                    return Err(self.blame(id.to_string().as_bytes(), super::NO_ID));
                }
                Number(0)
            }
            b"matchadd" => {
                let id = Some(at(3, -1)?).filter(|&id| id != -1);
                let (group, pattern) = (given[0].text()?, given[1].text()?);
                let id = self.add_match(&group, &pattern, at(2, 10)?, id)?;
                self.conceal_match(id, given.get(4))?;
                Number(id)
            }
            b"matchaddpos" => {
                let Value::List(list) = &given[1] else {
                    return Err("E686: Argument of matchaddpos() must be a List");
                };
                let list = list.items.borrow().clone();
                if list.is_empty() {
                    return Ok(Some(Number(-1)));
                }
                let mut places = Vec::new();
                for place in &list {
                    places.extend(place_of(place)?);
                }
                let id = Some(at(3, -1)?).filter(|&id| id != -1);
                let id = self.add_places(&given[0].text()?, places, at(2, 10)?, id)?;
                self.conceal_match(id, given.get(4))?;
                Number(id)
            }
            _ => return Ok(None),
        }))
    }
}
