//! Users and groups: their names, and what the receiver makes of those that the sender tells.
use crate::{
    options::Options,
    rules::matches,
    say::{Quit, Say, Shown},
};
use std::{collections::HashMap, os::unix::ffi::OsStringExt};

/// The pairs of --usermap or --groupmap.
pub fn split(spec: &[u8]) -> Vec<Vec<u8>> {
    spec.split(|b| *b == b',').map(<[u8]>::to_vec).collect()
}
fn number(text: &[u8]) -> Option<u32> {
    if text.is_empty() || !text.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(text).ok()?.parse().ok()
}

enum From {
    Ids(u32, u32),
    Name(Vec<u8>),
}
/// The users, or the groups, as the receiver sees them.
pub struct Map {
    users: bool,
    /// Go by the numbers alone.
    numeric: bool,
    wanted: Vec<(From, u32)>,
    known: HashMap<u32, u32>,
}
impl Map {
    pub fn new(o: &Options, users: bool, say: &Say) -> Result<Self, Quit> {
        let (pairs, option) = if users { (&o.users, "--usermap") } else { (&o.groups, "--groupmap") };
        let mut wanted = Vec::new();
        // The first fault that is told is the last one of the list.
        for pair in pairs.iter().rev() {
            let wrong = |place, what: &str, text: &[u8]| Err(Quit::saying(1, place, format!("{what}: {}", Shown(text))));
            let large = |text: &[u8]| text.iter().all(u8::is_ascii_digit) && !text.is_empty() && number(text).is_none();
            let Some(at) = pair.iter().position(|b| *b == b':') else {
                return wrong("uidlist.c(514)", &format!("No colon found in {option}"), pair);
            };
            let (from, to) = (&pair[..at], &pair[at + 1..]);
            if to.is_empty() {
                return wrong("uidlist.c(519)", &format!("No name found after colon {option}"), pair);
            }
            let range = from.iter().position(|b| *b == b'-').map(|dash| (&from[..dash], &from[dash + 1..]));
            let numbers = from.first().is_some_and(u8::is_ascii_digit);
            let (low, high) = range.filter(|_| numbers).unwrap_or((from, from));
            if let Some(large) = [low, high, to].into_iter().find(|text| large(text)) {
                return wrong("uidlist.c(85)", "Invalid ID number", large);
            }
            let from = match (number(low), number(high)) {
                (Some(low), Some(high)) => From::Ids(low, high),
                _ if numbers => return wrong("uidlist.c(529)", &format!("Invalid number in {option}"), from),
                _ => From::Name(from.to_vec()),
            };
            let Some(to) = number(to).or_else(|| Self::here(users, to)) else {
                say.error(format!("Unknown {option} name on receiver: {}\n", Shown(to)).as_bytes());
                continue;
            };
            wanted.push((from, to));
        }
        wanted.reverse();
        Ok(Self { users, numeric: o.numeric, wanted, known: HashMap::new() })
    }
    /// The number that a name has on this computer.
    fn here(users: bool, name: &[u8]) -> Option<u32> {
        if users { bu_sys::identity::user_by_name(name).map(|account| account.uid) } else { bu_sys::identity::group_id(name) }
    }
    /// The number here of the sender's ID, which has a NAME there.
    pub fn learn(&mut self, id: u32, name: Option<&[u8]>) -> u32 {
        let users = self.users;
        // The name of 0 is not sent by all, so it is looked up here.
        let own = if id == 0 && name.is_none() { self::name(users, 0) } else { None };
        let name = name.or(own.as_deref()).unwrap_or_default();
        let hit = self.wanted.iter().find(|(from, _)| match from {
            From::Ids(low, high) => (*low..=*high).contains(&id),
            From::Name(from) => matches(from, name),
        });
        let to = match hit {
            Some((_, to)) => *to,
            None if id == 0 || self.numeric || name.is_empty() => id,
            None => Self::here(users, name).unwrap_or(id),
        };
        self.known.insert(id, to);
        to
    }
    pub fn of(&mut self, id: u32) -> u32 {
        match self.known.get(&id) {
            Some(to) => *to,
            None => self.learn(id, None),
        }
    }
}
/// The name of a number here.
pub fn name(users: bool, id: u32) -> Option<Vec<u8>> {
    let name = if users { bu_sys::owner_name(id) } else { bu_sys::group_name(id) };
    name.map(OsStringExt::into_vec).filter(|name| !name.is_empty() && name.len() < 256)
}
/// The names that a sender tells, each once.
#[derive(Default)]
pub struct Names {
    known: HashMap<u32, Option<Vec<u8>>>,
    order: Vec<u32>,
}
impl Names {
    /// The name of ID, and whether it is asked for the first time.
    pub fn of(&mut self, users: bool, id: u32) -> (Option<&Vec<u8>>, bool) {
        let mut new = false;
        let order = &mut self.order;
        let name = self.known.entry(id).or_insert_with(|| {
            new = true;
            order.push(id);
            name(users, id)
        });
        (name.as_ref(), new)
    }
    pub fn all(&self) -> impl Iterator<Item = (u32, &Vec<u8>)> {
        self.order.iter().filter_map(|id| Some((*id, self.known.get(id)?.as_ref()?)))
    }
}
