//! Typing in another language: the option keymap with :loadkeymap, the mappings of :lmap, and
//! the option langmap. Vim's reference manual, mbyte.txt (mbyte-keymap), map.txt
//! (language-mapping), and options.txt.
use super::{functions::WHOLE, maps, read_line, Editor, Input, Result};
use bu_bytes::ByteSlice;
use std::{collections::BTreeMap, io::Write, os::unix::ffi::OsStrExt, path::PathBuf};

pub(crate) const OUTSIDE: &str = "E105: Using :loadkeymap not in a sourced file";
const EMPTY: &str = "E791: Empty keymap entry";
/// The variable with the name that is shown in the place of the one of the option.
const NAME: &[u8] = b"b:keymap_name";

/// What langmap makes of the characters that are typed for commands.
pub(crate) type Letters = BTreeMap<Vec<u8>, Vec<u8>>;

/// The characters of a list, each with whether it had a backslash.
fn characters(text: &[u8]) -> Vec<(Vec<u8>, bool)> {
    let mut all: Vec<(Vec<u8>, bool)> = Vec::new();
    let (mut rest, mut quoted) = (text, false);
    while let Some(unit) = rest.units().next() {
        let (one, tail) = rest.split_at(unit.width());
        rest = tail;
        if one == b"\\" && !quoted && !rest.is_empty() {
            quoted = true;
            continue;
        }
        all.push((one.to_vec(), std::mem::take(&mut quoted)));
    }
    all
}
/// Whether a text can be the name of a keymap.
pub(crate) fn is_name(value: &[u8]) -> bool {
    let fits = |b: &u8| b.is_ascii_alphanumeric() || b"-_.".contains(b);
    value.iter().all(fits)
}
/// Read a value of langmap: pairs of characters, or those of one list, a semicolon, and those of
/// another. The error is the whole message but for the setting.
pub(crate) fn letters(value: &[u8]) -> std::result::Result<Letters, Vec<u8>> {
    let missing = |from: &[u8]| {
        let start = &b"E357: 'langmap': Matching character missing for "[..];
        [start, from].concat()
    };
    let mut found = Letters::new();
    let all = characters(value);
    for part in all.split(|(one, quoted)| one == b"," && !quoted) {
        let middle = part.iter().position(|(one, quoted)| one == b";" && !quoted);
        let Some(middle) = middle else {
            for pair in part.chunks(2) {
                match pair {
                    [(from, _), (to, _)] => drop(found.insert(from.clone(), to.clone())),
                    [(from, _), ..] => return Err(missing(from)),
                    [] => {}
                }
            }
            continue;
        };
        let (from, to) = (&part[..middle], &part[middle + 1..]);
        for (at, (from, _)) in from.iter().enumerate() {
            let (to, _) = to.get(at).ok_or_else(|| missing(from))?;
            found.insert(from.clone(), to.clone());
        }
        if to.len() > from.len() {
            let start = &b"E358: 'langmap': Extra characters after semicolon: "[..];
            let rest = to[from.len()..].iter().flat_map(|(one, _)| one);
            return Err([start, &rest.copied().collect::<Vec<_>>()].concat());
        }
    }
    Ok(found)
}

/// The two words of a line after :loadkeymap, if it has any. A backslash goes from the first.
fn entry(line: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    let line = line.trim_ascii();
    if line.is_empty() || line.starts_with(b"\"") {
        return None;
    }
    let (from, rest) = line.split_at(line.iter().position(blank).unwrap_or(line.len()));
    let rest = rest.trim_ascii_start();
    let to = &rest[..rest.iter().position(blank).unwrap_or(rest.len())];
    let plain = characters(from).into_iter().flat_map(|(one, _)| one);
    Some((plain.collect(), to))
}

impl Editor {
    /// Look for the file of a keymap, which the option has to have.
    pub(crate) fn keymap_file(&mut self, name: &[u8]) -> Result<PathBuf> {
        let folders = self.runtime_folders();
        let inside = |end: &str| [name, end.as_bytes()].concat();
        let names = [inside("_utf-8.vim"), inside(".vim")];
        let mut paths = names.iter().flat_map(|name| {
            let name = std::ffi::OsStr::from_bytes(name);
            folders
                .iter()
                .map(move |folder| folder.join("keymap").join(name))
        });
        match paths.find(|path| path.is_file()) {
            Some(path) => Ok(path),
            None => {
                self.detail = [b"E544: Keymap file not found: kmp=", name].concat();
                Err(WHOLE)
            }
        }
    }
    /// The option keymap has a new value: load its file, or take away what the last one made.
    pub(crate) fn load_keymap(&mut self, out: &mut dyn Write) -> Result<()> {
        let name = self.value("keymap").to_vec();
        if name.is_empty() {
            self.unload_keymap();
            self.keymaps.remove(&self.number);
            self.forget_variable(NAME);
            return Ok(());
        }
        self.keymaps.entry(self.number).or_default();
        let path = self.keymap_file(&name)?.into_os_string();
        self.source_file(
            path.as_bytes(),
            &mut Input::typed(&mut std::io::empty()),
            out,
        )
    }
    /// A file that was not here before gets the mappings of the keymap that it has from others.
    pub(crate) fn inherit_keymap(&mut self, out: &mut dyn Write) -> Result<()> {
        if self.value("keymap").is_empty() || self.keymaps.contains_key(&self.number) {
            return Ok(());
        }
        self.load_keymap(out)
    }
    /// Take away the mappings that the last :loadkeymap of this file made.
    fn unload_keymap(&mut self) {
        let made = self.keymaps.get_mut(&self.number).map(std::mem::take);
        for keys in made.unwrap_or_default() {
            self.maps.forget_letter(self.number, &keys);
        }
    }
    /// :loadkeymap, which takes the lines that come after it.
    pub(crate) fn read_keymap(&mut self, input: &mut Input<'_>, out: &mut dyn Write) -> Result<()> {
        let file = |source: &super::startup::Source| source.file.is_some() && !source.function;
        if !self.sources.last().is_some_and(file) || input.list.is_none() {
            return Err(OUTSIDE);
        }
        self.unload_keymap();
        let mut lines = Vec::new();
        while let Some(line) = read_line(input.text())? {
            lines.push(line);
        }
        if let Some(source) = self.sources.last_mut() {
            // Measured: all of them are from after the last line.
            source.row += lines.len() + 1;
        }
        for line in lines {
            let Some((from, to)) = entry(&line) else {
                continue;
            };
            if to.is_empty() {
                self.report_there(EMPTY, out)?;
                continue;
            }
            let args = [b"<buffer> ", &from[..], b" ", to].concat();
            self.map_command(maps::LANGUAGE, &args, &mut std::io::sink())?;
            let keys = self.mapped_keys(&from);
            self.keymaps.entry(self.number).or_default().push(keys);
        }
        Ok(())
    }

    /// Whether any mapping is one of a language here.
    pub fn has_language(&self) -> bool {
        self.maps.has_letters(self.number)
    }
    /// The name of the language whose mappings text is typed with now.
    pub fn language_shown(&self) -> Option<Vec<u8>> {
        if self.num("iminsert") != 1 {
            return None;
        }
        let own = self.variable(NAME).and_then(|name| name.text().ok());
        let own = own.filter(|name| !name.is_empty());
        Some(own.unwrap_or_else(|| match self.value("keymap") {
            b"" => b"lang".to_vec(),
            name => name.to_vec(),
        }))
    }
    /// Whether such mappings are for what is typed: text, or a pattern.
    pub fn types_language(&self, pattern: bool) -> bool {
        match pattern.then(|| self.signed("imsearch")) {
            None | Some(-1) => self.num("iminsert") == 1,
            Some(how) => how == 1,
        }
    }
    /// Ctrl-^ while text or a pattern is typed.
    pub fn turn_language(&mut self, pattern: bool) {
        let key = match pattern && self.signed("imsearch") != -1 {
            true => "imsearch",
            false => "iminsert",
        };
        let on = self.has_language() && self.num(key) != 1;
        self.set_for_new(key, usize::from(on));
    }

    /// Whether langmap has anything for the keys that are typed, or for those of a mapping.
    pub fn has_letters(&self, mapped: bool) -> bool {
        !self.letters.is_empty() && (!mapped || self.flag("langremap"))
    }
    /// What langmap makes of a character.
    pub fn letter(&self, character: &[u8]) -> Option<&[u8]> {
        self.letters.get(character).map(Vec::as_slice)
    }
}
