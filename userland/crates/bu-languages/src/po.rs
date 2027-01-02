//! The text files of translations, as "The Format of PO Files" in the GNU gettext manual has them: `msgid`,
//! `msgid_plural`, and `msgstr`, each with strings in quotation marks, and comments.

#[derive(Default)]
struct Entry {
    message: Option<String>,
    plural: Option<String>,
    texts: Vec<String>,
    is_fuzzy: bool,
}

enum Part {
    Message,
    Plural,
    Text,
}

/// The messages that have a translation, as a catalog has them: a plural comes after its message and the
/// forms of a translation one after another, with a NUL byte between. An error begins with its line.
pub fn parse(text: &str) -> Result<Vec<(String, String)>, String> {
    let (mut entries, mut entry, mut part) = (Vec::new(), Entry::default(), None);
    for (number, line) in text.lines().enumerate() {
        let wrong = |what: &str| format!("{}: {what}", number + 1);
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            // The comments of an entry come before it.
            if !entry.texts.is_empty() {
                finish(&mut entry, &mut entries);
                part = None;
            }
            entry.is_fuzzy |= line.starts_with("#,") && line.contains("fuzzy");
            continue;
        }
        let (word, string) = line.split_at(line.find('"').ok_or_else(|| wrong("no string"))?);
        let string = unquoted(string).ok_or_else(|| wrong("no whole string"))?;
        match word.trim_end() {
            "" => {}
            "msgid" => {
                if !entry.texts.is_empty() {
                    finish(&mut entry, &mut entries);
                }
                if entry.message.is_some() {
                    return Err(wrong("the message before has no msgstr"));
                }
                entry.message = Some(String::new());
                part = Some(Part::Message);
            }
            "msgid_plural" => {
                entry.plural = Some(String::new());
                part = Some(Part::Plural);
            }
            word if word == "msgstr" || word == format!("msgstr[{}]", entry.texts.len()) => {
                entry.texts.push(String::new());
                part = Some(Part::Text);
            }
            _ => return Err(wrong("no line of an entry")),
        }
        let text = match part {
            Some(Part::Message) => entry.message.as_mut(),
            Some(Part::Plural) => entry.plural.as_mut(),
            Some(Part::Text) => entry.texts.last_mut(),
            None => None,
        };
        text.ok_or_else(|| wrong("a string without its word"))?.push_str(&string);
    }
    finish(&mut entry, &mut entries);
    Ok(entries)
}

/// An entry with an empty translation is one that somebody has still to write, and a fuzzy one is a guess.
fn finish(entry: &mut Entry, entries: &mut Vec<(String, String)>) {
    let entry = std::mem::take(entry);
    let Some(mut message) = entry.message else { return };
    if entry.is_fuzzy || entry.texts.is_empty() || entry.texts.iter().any(String::is_empty) {
        return;
    }
    if let Some(plural) = entry.plural {
        message.push('\0');
        message.push_str(&plural);
    }
    entries.push((message, entry.texts.join("\0")));
}

fn unquoted(string: &str) -> Option<String> {
    let inner = string.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        out.push(match c {
            '"' => return None,
            '\\' => match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                c @ ('"' | '\\') => c,
                _ => return None,
            },
            c => c,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GERMAN: &str = r#"# A note.
msgid ""
msgstr ""
"Language: de\n"

msgid "a \"b\"\n"
msgstr "ein \"b\"\n"
msgid "%d file"
msgid_plural "%d files"
msgstr[0] "%d Datei"
msgstr[1] "%d "
"Dateien"

msgid "nothing yet"
msgstr ""
#, fuzzy
msgid "a guess"
msgstr "geraten"
"#;

    #[test]
    fn entries_of_a_file() {
        let found = parse(GERMAN).unwrap();
        let found: Vec<_> = found.iter().map(|(a, b)| (&a[..], &b[..])).collect();
        let expected =
            [("", "Language: de\n"), ("a \"b\"\n", "ein \"b\"\n"), ("%d file\0%d files", "%d Datei\0%d Dateien")];
        assert_eq!(found, expected);
    }

    #[test]
    fn errors_name_their_line() {
        for (text, expected) in [
            ("msgid \"a\"\nmsgid \"b\"\n", "2: the message before has no msgstr"),
            ("msgid \"a\nmsgstr \"b\"\n", "1: no whole string"),
            ("msgid \"a\"\nmsgstr[1] \"b\"\n", "2: no line of an entry"),
            ("\"a\"\n", "1: a string without its word"),
            ("hello\n", "1: no string"),
            ("msgid \"a\"b\"\n", "1: no whole string"),
        ] {
            assert_eq!(parse(text), Err(expected.into()));
        }
    }
}
