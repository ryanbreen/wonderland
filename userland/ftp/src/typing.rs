//! A command that a user edits at a terminal, the history, and the names of files here that Tab
//! completes, which are those that the original offers.
use crate::{
    input::{broken, Watch},
    names,
};
use bu_prompt::{
    complete::{Kind, Matches},
    editor::Host,
    reader::{Reader, Signals, Typed},
    settings::Settings,
    words::{file_names, kind_of, slash_of, Place},
};
use std::{
    cell::Cell,
    io::{self, Write},
};

struct Keys(Cell<Watch>);
impl Signals for Keys {
    fn interrupted(&self) -> bool {
        self.0.get().check().is_err()
    }
    fn clear(&self) {
        self.0.set(Watch::new());
    }
}

pub struct Typing(Reader);
impl Typing {
    pub fn new() -> io::Result<Self> {
        let mut reader = Reader::default();
        let messages = reader.configure("ftp");
        bu_sys::messages().write_all(&messages)?;
        Ok(Self(reader))
    }
    /// The next line, or nothing at the end.
    pub fn line(&mut self, prompt: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let keys = Keys(Cell::new(Watch::new()));
        match self.0.read(prompt, &mut Files, &keys)? {
            Typed::Line(line) => Ok(Some(line)),
            Typed::Interrupted => Err(broken()),
            Typed::End => Ok(None),
        }
    }
}

/// What a word means that ends where the user types.
fn meaning(word: &[u8], quote: Option<u8>) -> Vec<u8> {
    let whole = [word, quote.as_slice()].concat();
    let word = names::words(&whole).into_iter().next();
    word.map(|(word, _)| word).unwrap_or_default()
}

struct Files;
impl Host for Files {
    fn matches(
        &mut self,
        line: &[u8],
        point: usize,
        _kind: Kind,
        settings: &Settings,
    ) -> Option<Matches> {
        let line = &line[..point];
        // An apostrophe is a letter here, and not a quote as in the shell.
        let letters: Vec<_> = line
            .iter()
            .map(|b| if *b == b'\'' { b'x' } else { *b })
            .collect();
        let place = Place::find(&letters, b" \t");
        let quote = place.quote.map(|(quote, _)| quote);
        let head = line[place.start..place.tail].to_vec();
        let inside = place.quote.filter(|(_, at)| *at < place.tail);
        let inside = inside.map(|(quote, _)| quote);
        let directory = meaning(&head, inside);
        let typed = meaning(&[inside.as_slice(), &line[place.tail..]].concat(), quote);
        let mut names = file_names(&directory, &typed, settings);
        // What a name does to the line or to the terminal is not up to who made the file.
        names.retain(|name| !name.iter().any(u8::is_ascii_control));
        let suffix = match &names[..] {
            [name] => {
                let path = [&directory[..], name].concat();
                self.slash(&path, *name == typed, settings).unwrap_or(b" ")
            }
            _ => b" ",
        };
        Some(Matches {
            start: place.start,
            head,
            directory,
            typed: typed.len(),
            quote,
            opens: place.quote.is_some_and(|(_, at)| at >= place.tail),
            names,
            files: true,
            suffix: suffix.to_vec(),
            ..Matches::default()
        })
    }
    fn quote(&mut self, text: &[u8], quote: Option<u8>, _starts: bool) -> Vec<u8> {
        let special = |b: &u8| quote.is_none() && b" \t\"\\".contains(b);
        let escaped = |b| [special(b).then_some(b'\\'), Some(*b)];
        text.iter().flat_map(escaped).flatten().collect()
    }
    fn has_braces(&self) -> bool {
        false
    }
    fn needs_quotes(&mut self, name: &[u8]) -> bool {
        self.quote(name, None, true) != name
    }
    fn slash(&mut self, path: &[u8], typed: bool, settings: &Settings) -> Option<&'static [u8]> {
        slash_of(path, typed, settings)
    }
    fn kind_of(&mut self, path: &[u8]) -> Option<u8> {
        kind_of(path, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_with_a_blank_is_one_word() {
        let root = std::env::temp_dir().join(format!("ftp-typing-{}", std::process::id()));
        std::fs::create_dir_all(root.join("sub dir")).unwrap();
        std::fs::write(root.join("sub dir/a\nb"), "").unwrap();
        std::fs::write(root.join("O'Brien"), "").unwrap();
        let start = format!("lcd {}/", root.display());
        let find = |text: &str| {
            let line = format!("{start}{text}").into_bytes();
            let settings = Settings::default();
            let found = Files.matches(&line, line.len(), Kind::Any, &settings);
            let found = found.unwrap();
            (found.names, found.suffix)
        };
        assert_eq!(find("su"), (vec![b"sub dir".to_vec()], b"/".to_vec()));
        assert_eq!(find("sub\\ d").0, [b"sub dir"]);
        assert_eq!(find("O'Br"), (vec![b"O'Brien".to_vec()], b" ".to_vec()));
        assert!(find("sub\\ dir/").0.is_empty());
        std::fs::remove_dir_all(root).unwrap();
        assert_eq!(Files.quote(b"a \"b", None, true), b"a\\ \\\"b");
        assert_eq!(Files.quote(b"a b", Some(b'"'), true), b"a b");
    }
}
