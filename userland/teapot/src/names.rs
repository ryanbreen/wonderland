//! The names of servers, which a map with hostnames has too: the "Server names" page of the
//! documentation says in which order they count.
use crate::value::Pattern;
use bu_pcre::Captures;
use std::{collections::HashMap, rc::Rc};

pub struct ServerNames<T> {
    exact: HashMap<Vec<u8>, T>,
    /// The ends of `*.example.org`, with the dot, and the starts of `mail.*`, the longest first.
    ends: Vec<(Vec<u8>, T)>,
    starts: Vec<(Vec<u8>, T)>,
    patterns: Vec<(Rc<Pattern>, T)>,
}
impl<T> Default for ServerNames<T> {
    fn default() -> Self {
        Self {
            exact: HashMap::new(),
            ends: Vec::new(),
            starts: Vec::new(),
            patterns: Vec::new(),
        }
    }
}
/// What was found, with the pattern that did.
pub struct Match<'a, T> {
    pub value: &'a T,
    pub by: Option<(&'a Rc<Pattern>, Captures)>,
}
impl<T: Clone> ServerNames<T> {
    pub fn add_exact(&mut self, name: Vec<u8>, value: T) -> bool {
        let is_new = !self.exact.contains_key(&name);
        if is_new {
            self.exact.insert(name, value);
        }
        is_new
    }
    pub fn add_pattern(&mut self, pattern: Rc<Pattern>, value: T) {
        self.patterns.push((pattern, value));
    }
    /// Add a name in one of its forms, in small letters. False means that it is there already.
    pub fn add(&mut self, name: &[u8], value: T) -> bool {
        let (list, part) = if let Some(end) = name.strip_prefix(b"*") {
            (&mut self.ends, end)
        } else if let Some(start) = name.strip_suffix(b"*") {
            (&mut self.starts, start)
        } else if let Some(base) = name.strip_prefix(b".") {
            return self.add_exact(base.into(), value.clone())
                & self.add(&[b"*", name].concat(), value);
        } else {
            return self.add_exact(name.into(), value);
        };
        let place = list.partition_point(|(known, _)| known.len() >= part.len());
        let is_new = !list.iter().any(|(known, _)| known == part);
        if is_new {
            list.insert(place, (part.into(), value));
        }
        is_new
    }
    /// Find a name, which is in small letters, and for the patterns also as it came.
    pub fn find(&self, name: &[u8], text: &[u8]) -> Option<Match<'_, T>> {
        self.find_plain(name).or_else(|| self.find_pattern(text))
    }
    pub fn find_plain(&self, name: &[u8]) -> Option<Match<'_, T>> {
        let longer = |part: &Vec<u8>| name.len() > part.len();
        let end = |(part, _): &&(Vec<u8>, T)| longer(part) && name.ends_with(part);
        let start = |(part, _): &&(Vec<u8>, T)| longer(part) && name.starts_with(part);
        let value = (self.exact.get(name))
            .or_else(|| self.ends.iter().find(end).map(|(_, value)| value))
            .or_else(|| self.starts.iter().find(start).map(|(_, value)| value))?;
        Some(Match { value, by: None })
    }
    pub fn find_pattern(&self, name: &[u8]) -> Option<Match<'_, T>> {
        self.patterns.iter().find_map(|(pattern, value)| {
            let captures = pattern.captures(name)?;
            Some(Match {
                value,
                by: Some((pattern, captures)),
            })
        })
    }
}

/// Whether a star stands only for the first label or the last one.
pub fn is_valid(name: &[u8]) -> bool {
    let middle = name
        .strip_prefix(b"*.")
        .or_else(|| name.strip_suffix(b".*"))
        .unwrap_or(name);
    !middle.is_empty() && !middle.contains(&b'*') && !middle.contains(&0)
}
