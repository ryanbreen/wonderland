//! ls and df.
use crate::session::Session;
use bu_glob::Text;
use bu_sftp::{copy::print, line, paths, say, shown, stop, why, Result};
use bu_ssh::sftp::{Attributes, Error, Extra, MISSING};
use std::{cmp::Reverse, collections::BTreeMap, io, os::fd::AsFd};

/// The names of users (0) and groups (1) that the server told.
#[derive(Default)]
pub struct Owners([BTreeMap<u32, Vec<u8>>; 2]);

struct Row {
    /// As it is shown.
    name: Vec<u8>,
    known: Attributes,
    /// The line that the server has for it.
    long: Option<Vec<u8>>,
}
/// A number with a unit, in at most four digits.
fn short(bytes: u64) -> String {
    let (mut size, mut unit) = (bytes as f64, 0);
    while size >= 1023.5 && unit < 6 {
        size /= 1024.0;
        unit += 1;
    }
    let unit = b"BKMGTPE"[unit] as char;
    match unit == 'B' || size >= 99.95 {
        true => format!("{size:.0}{unit}"),
        false => format!("{size:.1}{unit}"),
    }
}

impl Session {
    pub fn list(&mut self, letters: &[u8], path: Option<&Text>) -> Result<bool> {
        let has = |letter| letters.contains(&letter);
        let long = has(b'l') || has(b'n');
        let mut rows = Vec::new();
        let mut widest = 0;
        let whole = Text::pattern(b"");
        let pattern = path.unwrap_or(&whole);
        let (found, mut fine) = match path {
            Some(path) => paths::chosen(&mut self.server, &self.here, path)?,
            None => (vec![self.here.clone()], true),
        };
        let folder = match &found[..] {
            [] if !fine => return Ok(false),
            [] => {
                let path = paths::join(&self.here, pattern.bytes());
                say(&format!("Can't ls: \"{}\" not found", shown(&path)));
                return Ok(false);
            }
            [one] if paths::is_folder(&mut self.server, one)? => Some(one),
            _ => None,
        };
        // A name is shown as the user wrote the path.
        let absolute = pattern.bytes().starts_with(b"/");
        let start = [&self.here[..], b"/"].concat();
        let own = |path: &[u8]| match path.strip_prefix(&start[..]) {
            Some(rest) if !absolute => rest.to_vec(),
            _ => path.to_vec(),
        };
        if let Some(folder) = folder {
            let entries = match paths::entries(&mut self.server, folder)? {
                Ok(entries) => entries,
                Err(why) => {
                    say(&format!("remote readdir(\"{}\"): {why}", shown(folder)));
                    return Ok(false);
                }
            };
            for entry in entries {
                if entry.name.starts_with(b".") && !has(b'a') {
                    continue;
                }
                let name = match path {
                    Some(_) => paths::join(&own(folder), &entry.name),
                    None => entry.name.clone(),
                };
                widest = widest.max(shown(&name).chars().count());
                rows.push(Row {
                    name,
                    known: entry.attributes,
                    long: Some(entry.long),
                });
            }
        } else {
            for path in found {
                if stop::interrupted() {
                    return Ok(false);
                }
                let looks = long || has(b't') || has(b'S');
                let known = match self.server.stat(&path, !looks) {
                    Ok(known) => known,
                    // A link can lead to nothing.
                    Err(Error::Status(MISSING)) => Attributes::default(),
                    Err(error) => {
                        let why = why(error)?;
                        say(&format!("remote stat \"{}\": {why}", shown(&path)));
                        fine = false;
                        continue;
                    }
                };
                widest = widest.max(shown(&path).chars().count());
                let mut name = own(&path);
                if known.is_dir() && !name.ends_with(b"/") {
                    name.push(b'/');
                }
                rows.push(Row {
                    name,
                    known,
                    long: None,
                });
            }
        }
        if !has(b'f') {
            rows.sort_by(|a, b| a.name.cmp(&b.name));
            if has(b't') {
                rows.sort_by_key(|row| Reverse(row.known.times.map(|(_, modified)| modified)));
            } else if has(b'S') {
                rows.sort_by_key(|row| Reverse(row.known.size));
            }
            if has(b'r') {
                rows.reverse();
            }
        }
        if long {
            return Ok(self.long(&rows, has(b'n'), has(b'h'))? && fine);
        }
        if has(b'1') {
            rows.iter().for_each(|row| print(&shown(&row.name)));
            return Ok(fine);
        }
        let width = match bu_sys::terminal::window_size(io::stdout().as_fd()) {
            Ok(size) if size.ws_col > 0 => usize::from(size.ws_col),
            _ => 80,
        };
        let columns = (width / (widest + 2)).max(1);
        let room = width / columns;
        for row in rows.chunks(columns) {
            let line = row.iter().map(|one| {
                let name = shown(&one.name);
                let blanks = room.saturating_sub(name.chars().count());
                name + &" ".repeat(blanks)
            });
            print(&line.collect::<String>());
        }
        Ok(fine)
    }
    fn long(&mut self, rows: &[Row], numbers: bool, units: bool) -> Result<bool> {
        let told = !numbers && self.server.has(Extra::Names);
        if told {
            self.learn(rows)?;
        }
        let (zone, now) = (bu_utmp::zone(), bu_utmp::now());
        for row in rows {
            // A server that tells no names has them in its own line.
            if let Some(line) = row.long.as_ref().filter(|_| !numbers && !units && !told) {
                let end = line.len().saturating_sub(paths::base(&row.name).len());
                print(&(shown(&line[..end]) + &shown(&row.name)));
                continue;
            }
            let (user, group) = row.known.owner.unwrap_or_default();
            let owner = |kind: usize, id: u32| match self.owners.0[kind].get(&id) {
                Some(name) if told && !name.is_empty() => shown(name),
                _ => id.to_string(),
            };
            let size = row.known.size.unwrap_or(0);
            let size = if units { short(size) } else { size.to_string() };
            let date = match row.known.times {
                Some((_, modified)) => line::date(modified.into(), &zone, now),
                None => String::new(),
            };
            let head = line::head(
                row.known.mode.unwrap_or(0),
                "?",
                [&owner(0, user), &owner(1, group)],
                &size,
                &date,
            );
            let name = match row.long {
                Some(_) => &row.name[..],
                // The slash is no part of the name in a long line.
                None => row.name.strip_suffix(b"/").unwrap_or(&row.name),
            };
            print(&(head + &shown(name)));
        }
        Ok(true)
    }
    /// Ask for the names of the owners that are not known yet.
    fn learn(&mut self, rows: &[Row]) -> Result<()> {
        let new = |kind: usize| {
            let ids = rows.iter().filter_map(|row| row.known.owner);
            let ids = ids.map(|(user, group)| [user, group][kind]);
            let mut ids: Vec<u32> = ids
                .filter(|id| !self.owners.0[kind].contains_key(id))
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let ids = [new(0), new(1)];
        for (users, groups) in split(&ids[0]).zip(split(&ids[1])) {
            if users.is_empty() && groups.is_empty() {
                break;
            }
            let names = match self.server.names(users, groups) {
                Ok(names) => names,
                Err(Error::Status(_)) => return Ok(()),
                Err(error) => return Err(error.into()),
            };
            for (kind, (ids, names)) in [users, groups].into_iter().zip(names).enumerate() {
                self.owners.0[kind].extend(ids.iter().copied().zip(names));
            }
        }
        Ok(())
    }
    pub fn space(&mut self, letters: &[u8], path: Option<&Text>) -> Result<bool> {
        if !self.has(Extra::Space) {
            return Ok(false);
        }
        let path = match path {
            Some(path) => paths::join(&self.here, path.bytes()),
            None => self.here.clone(),
        };
        let numbers = match self.server.space(&path) {
            Ok(numbers) => numbers,
            Err(error) => {
                let why = why(error)?;
                say(&format!("remote statvfs \"{}\": {why}", shown(&path)));
                return Ok(false);
            }
        };
        let part = |used: u64, all: u64| (u128::from(used) * 100).checked_div(all.into());
        let part = |used, all| part(used, all).map_or("ERR".to_owned(), |part| part.to_string());
        // The order is that of `bu_ssh::sftp::SPACES`.
        let [_, size, blocks, free, available, files, spare, usable, ..] = numbers[..] else {
            return Ok(false);
        };
        if letters.contains(&b'i') {
            let used = files.saturating_sub(spare);
            print("     Inodes        Used       Avail      (root)    %Capacity");
            print(&format!(
                "{files:>11} {used:>11} {usable:>11} {spare:>11}         {:>3}%",
                part(used, files)
            ));
            return Ok(true);
        }
        let used = blocks.saturating_sub(free);
        let sizes = [blocks, used, available, free].map(|n| n.saturating_mul(size));
        let part = part(used, blocks);
        match letters.contains(&b'h') {
            true => {
                let [all, used, available, free] = sizes.map(|n| match short(n) {
                    text if text.ends_with('B') => text,
                    text => text + "B",
                });
                print("    Size     Used    Avail   (root)    %Capacity");
                print(&format!(
                    "{all:>8} {used:>8} {available:>8} {free:>8}         {part:>3}%"
                ));
            }
            false => {
                let [all, used, available, free] = sizes.map(|n| n / 1024);
                print("        Size         Used        Avail       (root)    %Capacity");
                print(&format!(
                    "{all:>12} {used:>12} {available:>12} {free:>12}         {part:>3}%"
                ));
            }
        }
        Ok(true)
    }
}
/// Groups of numbers that fit in one request, and then nothing for ever.
fn split(ids: &[u32]) -> impl Iterator<Item = &[u32]> {
    ids.chunks(1024).chain(std::iter::repeat(&[][..]))
}

#[test]
fn sizes_have_at_most_four_digits() {
    for (bytes, text) in [
        (0, "0B"),
        (1023, "1023B"),
        (1024, "1.0K"),
        (3_000_000, "2.9M"),
        (102_400, "100K"),
        (1_048_575, "1.0M"),
        (u64::MAX, "16.0E"),
    ] {
        assert_eq!(short(bytes), text);
    }
}
