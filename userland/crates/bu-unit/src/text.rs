//! The text of unit files, by systemd.syntax(7): sections, settings, comments, lines that go on,
//! and lists of words.

/// The longest line, with those that go on in it.
const LINE: usize = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Section(String),
    Set {
        key: String,
        value: String,
    },
    /// A line of a section that sets nothing.
    Bare,
    /// A line that stands before any section.
    Outside,
}

/// What makes the whole file worthless, with the number of its line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Broken(pub usize, pub String);

/// The items of a file, each with the number of the last line that it stands on.
pub fn read(text: &[u8]) -> Result<Vec<(usize, Item)>, Broken> {
    let mut items = Vec::new();
    let mut whole: Vec<u8> = Vec::new();
    let mut goes_on = false;
    let mut inside = false;
    let mut count = 0;
    for (n, line) in text.split(|&b| b == b'\n').enumerate() {
        count = n + 1;
        let start = line.trim_ascii_start();
        if matches!(start.first(), Some(b'#' | b';')) || (start.is_empty() && !goes_on) {
            continue;
        }
        if whole.len() + line.len() > LINE {
            return Err(Broken(count, "Line too long".into()));
        }
        // An even number of backslashes at the end are themselves.
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let slashes = line.iter().rev().take_while(|&&b| b == b'\\').count();
        goes_on = slashes % 2 == 1;
        if goes_on {
            whole.extend(&line[..line.len() - 1]);
            whole.push(b' ');
            continue;
        }
        whole.extend(line);
        items.extend(item(&whole, count, &mut inside)?.map(|item| (count, item)));
        whole.clear();
    }
    if !whole.is_empty() {
        items.extend(item(&whole, count, &mut inside)?.map(|item| (count, item)));
    }
    Ok(items)
}

fn item(line: &[u8], number: usize, inside: &mut bool) -> Result<Option<Item>, Broken> {
    let line = String::from_utf8_lossy(line.trim_ascii());
    if line.is_empty() {
        return Ok(None);
    }
    if let Some(name) = line.strip_prefix('[') {
        let Some(name) = name.strip_suffix(']') else {
            return Err(Broken(number, format!("Invalid section header '{line}'")));
        };
        *inside = true;
        return Ok(Some(Item::Section(name.into())));
    }
    if !*inside {
        return Ok(Some(Item::Outside));
    }
    Ok(Some(line.split_once('=').map_or(
        Item::Bare,
        |(key, value)| Item::Set {
            key: key.trim_end().into(),
            value: value.trim_start().into(),
        },
    )))
}

/// The words of a list. Quotes hold a word together, and backslashes stay, because names of units
/// have them. None if a quote is not closed.
pub fn words(text: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, quote) {
            ('\\', _) => {
                let word = word.get_or_insert_default();
                word.push(c);
                word.extend(chars.next());
            }
            (_, Some(end)) if c == end => quote = None,
            ('"' | '\'', None) if word.is_none() => {
                quote = Some(c);
                word = Some(String::new());
            }
            (_, None) if c.is_ascii_whitespace() => found.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    found.extend(word);
    quote.is_none().then_some(found)
}
