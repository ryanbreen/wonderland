//! The explanations of messages, by "Journal Message Catalogs": text files in which each entry has
//! the identifier of a message, a few headings, and prose. The files themselves are read, and no
//! index of them.
use super::{fail, Error, Options};
use bu_sdjournal::{hex, id, Id};
use bu_sys::below::{read_regular, Folder};
use std::{collections::BTreeMap, io::IsTerminal, path::Path};

/// A file of explanations is far shorter than this.
const LONGEST: u64 = 16 << 20;

/// The explanations in the language that is asked for, or in English.
pub struct Catalog(BTreeMap<Id, String>);

/// The languages to look for, with the best one first, and none for English.
fn languages() -> Vec<String> {
    let set = ["LC_ALL", "LC_MESSAGES", "LANG"].iter();
    let set = set.filter_map(|name| std::env::var(name).ok());
    let locale = set.into_iter().find(|value| !value.is_empty());
    let locale = locale.unwrap_or_default();
    let name = locale.split(['.', '@']).next().unwrap_or("");
    let short = name.split('_').next().unwrap_or("");
    let mut all = vec![name.to_owned(), short.to_owned(), String::new()];
    all.dedup();
    all
}

/// The entries of one file: the identifier, the language, and the text.
fn read(text: &str) -> Vec<(Id, String, String)> {
    let mut found: Vec<(Id, String, String)> = Vec::new();
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let start = line.strip_prefix("-- ").map(|rest| rest.trim_end());
        let start = start.and_then(|rest| {
            let (name, language) = rest.split_once(' ').unwrap_or((rest, ""));
            // Prose can begin with dashes as well.
            Some((id(name).filter(|_| name.len() == 32)?, language.trim()))
        });
        match (start, found.last_mut()) {
            (Some((id, language)), _) => found.push((id, language.into(), String::new())),
            (None, Some((_, _, text))) => {
                text.push_str(line);
                text.push('\n');
            }
            (None, None) => {}
        }
    }
    for (_, _, text) in &mut found {
        text.truncate(text.trim_end().len());
    }
    found
}

impl Catalog {
    pub fn load(root: &Path) -> Self {
        let set = std::env::var_os("SYSTEMD_CATALOG_SOURCES").filter(|set| !set.is_empty());
        let folder = match &set {
            Some(folder) => Folder::new(Path::new(folder), Path::new("")),
            None => Folder::new(root, Path::new("usr/lib/systemd/catalog")),
        };
        let Ok(folder) = folder else {
            return Self(BTreeMap::new());
        };
        let files = folder.names(&folder.path).unwrap_or_default().into_iter();
        let mut files: Vec<_> = files.map(|name| folder.path.join(name)).collect();
        files.retain(|path| path.extension().is_some_and(|end| end == "catalog"));
        files.sort();
        let languages = languages();
        let mut best: BTreeMap<Id, (usize, String)> = BTreeMap::new();
        for path in files {
            let text = folder.file(&path);
            let Ok(text) = text.and_then(|file| read_regular(file, LONGEST)) else {
                continue;
            };
            // `NAME.LANGUAGE.catalog` has entries of one language, which do not say so.
            let stem = path.file_stem().unwrap_or_default();
            let own = Path::new(stem).extension().unwrap_or_default();
            let own = own.to_string_lossy();
            for (id, language, text) in read(&String::from_utf8_lossy(&text)) {
                let language = if language.is_empty() {
                    &own
                } else {
                    &*language
                };
                let Some(rank) = languages.iter().position(|known| known == language) else {
                    continue;
                };
                // Of two in the same language, the later file counts.
                if best.get(&id).is_none_or(|(known, _)| rank <= *known) {
                    best.insert(id, (rank, text));
                }
            }
        }
        Self(best.into_iter().map(|(id, (_, text))| (id, text)).collect())
    }

    /// The explanation of a message, with its own fields in the places of their names.
    pub fn explain(&self, get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
        let text = self.0.get(&id(&get("MESSAGE_ID")?)?)?;
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some((before, after)) = rest.split_once('@') {
            out.push_str(before);
            let name = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
            let end = after.find(|c| !name(c)).unwrap_or(after.len());
            match after[end..].strip_prefix('@').filter(|_| end > 0) {
                Some(next) => {
                    match get(&after[..end]) {
                        // It could have anything in it.
                        Some(value) => out.push_str(&crate::safe(&value)),
                        None => out.push_str(&after[..end]),
                    }
                    rest = next;
                }
                None => {
                    out.push('@');
                    rest = after;
                }
            }
        }
        out.push_str(rest);
        Some(out)
    }
}

/// --list-catalog and --dump-catalog.
pub fn list(o: &Options) -> Result<u8, Error> {
    let catalog = Catalog::load(o.root());
    let mut wanted = Vec::new();
    for word in &o.words {
        let Some(id) = id(word) else {
            let word = crate::safe(word);
            fail::<()>(format!("Failed to parse id128 '{word}': Invalid argument\nFailed to list catalog: Invalid argument"))?;
            continue;
        };
        if !catalog.0.contains_key(&id) {
            let id = hex(&id);
            fail::<()>(format!("Failed to retrieve catalog entry for '{id}': No such file or directory\nFailed to list catalog: No such file or directory"))?;
        }
        wanted.push(id);
    }
    if wanted.is_empty() {
        wanted.extend(catalog.0.keys().copied());
    }
    let terminal = std::io::stdout().is_terminal();
    o.page(|out| {
        for id in &wanted {
            let Some(text) = catalog.0.get(id) else {
                continue;
            };
            let clean = |line: &str| {
                let line = bu_journal::visible(line.as_bytes(), terminal);
                String::from_utf8_lossy(&line).into_owned()
            };
            let text = &text.lines().map(clean).collect::<Vec<_>>().join("\n");
            if o.what == super::Do::DumpCatalog {
                writeln!(out, "-- {}\n{text}\n", hex(id))?;
                continue;
            }
            let heading = |name: &str| {
                let mut lines = text.lines().take_while(|line| !line.is_empty());
                let value = lines.find_map(|line| line.strip_prefix(name)?.strip_prefix(':'));
                value.map_or("n/a", str::trim)
            };
            writeln!(
                out,
                "{} {}: {}",
                hex(id),
                heading("Defined-By"),
                heading("Subject")
            )?;
        }
        Ok(())
    })?;
    Ok(0)
}

#[test]
fn entries_have_headings_and_names_of_fields() {
    let text = "# comment\nstray\n-- 0123456789abcdef0123456789abcdef\nSubject: Of @NAME@\n\
        Defined-By: us\n\n-- not an entry\nIt has @NAME@, @NONE@, a@b, and @.\n\n\
        -- 0123456789abcdef0123456789abcdef de\nSubject: Von\n";
    let found = read(text);
    assert_eq!(found.len(), 2);
    assert_eq!(found[1].1, "de");
    let catalog = Catalog([(found[0].0, found[0].2.clone())].into());
    let get = |name: &str| match name {
        "MESSAGE_ID" => Some("0123456789abcdef0123456789abcdef".to_owned()),
        "NAME" => Some("a\x1bz".to_owned()),
        _ => None,
    };
    let text = catalog.explain(&get).unwrap();
    assert!(
        text.ends_with("-- not an entry\nIt has a\\033z, NONE, a@b, and @."),
        "{text}"
    );
}
