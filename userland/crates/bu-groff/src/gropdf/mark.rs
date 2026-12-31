//! What `pdfmark` tells a PDF about its document: outlines, links, places, and facts.
//! Its language is the PostScript of a list of keys and values.
use super::file;
use std::iter::Peekable;

/// A value as it goes into a PDF, and where it was a number, with what it counts.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    /// The second is true for basic units, which `u` after the number says.
    Number(f64, bool),
    Name(String),
    Text(String),
    List(Vec<Value>),
    Book(Vec<(String, Value)>),
    Other(String),
}

impl Value {
    /// The value in the notation of PDF.
    pub(super) fn written(&self) -> String {
        match self {
            Self::Number(n, units) => {
                let n = if *units { n / 1000.0 } else { *n };
                crate::output::decimal(n)
            }
            Self::Name(name) => file::name(name),
            Self::Text(text) => file::text(text),
            Self::List(list) => {
                let list: Vec<_> = list.iter().map(Self::written).collect();
                format!("[{}]", list.join(" "))
            }
            Self::Book(entries) => {
                let mut out = String::from("<<");
                for (key, value) in entries {
                    out += &entry(key, value);
                }
                out + ">>"
            }
            // No other word means anything here.
            Self::Other(word) => match word.as_str() {
                "true" | "false" => word.clone(),
                _ => "null".into(),
            },
        }
    }

    /// Whether `of` is true of a key or a value in it, at any depth.
    fn has(&self, of: &dyn Fn(&str, &Value) -> bool) -> bool {
        match self {
            Self::List(list) => list.iter().any(|value| of("", value) || value.has(of)),
            Self::Book(entries) => any(entries, of),
            _ => false,
        }
    }

    pub(super) fn number(&self) -> Option<f64> {
        match self {
            Self::Number(n, false) => Some(*n),
            Self::Number(n, true) => Some(n / 1000.0),
            _ => None,
        }
    }
}

/// A key and its value, as a dictionary has them.
pub(super) fn entry(key: &str, value: &Value) -> String {
    format!("{} {}", file::name(key), value.written())
}

/// Whether `of` is true of one of the entries, or of what is in them.
fn any(entries: &Entries, of: &dyn Fn(&str, &Value) -> bool) -> bool {
    entries
        .iter()
        .any(|(key, value)| of(key, value) || value.has(of))
}

/// What a reader may take as a call to run a program, or to send or fetch something.
const ACTIONS: &str = "Launch JavaScript JS ImportData SubmitForm Rendition RichMedia \
    RichMediaExecute Movie Sound Screen GoToE EmbeddedFile EmbeddedFiles FileAttachment XFA";

/// Whether a mark, or a link in it, can start a program.
pub(super) fn is_active(entries: &Entries) -> bool {
    let known = |name: &str| ACTIONS.split_whitespace().any(|action| action == name);
    any(entries, &|key, value| {
        let scheme = match value {
            Value::Text(address) if key == "URI" => crate::source::scheme(address),
            Value::Name(name) if known(name) => return true,
            _ => None,
        };
        let schemes = ["file", "javascript", "vbscript", "data"];
        known(key) || scheme.is_some_and(|scheme| schemes.contains(&&*scheme))
    })
}

/// Whether a value is a number, a name, a text, or a list of them. Only a book could be an
/// action.
fn is_plain_value(value: &Value) -> bool {
    match value {
        Value::Number(..) | Value::Name(_) | Value::Text(_) => true,
        Value::List(list) => list.iter().all(is_plain_value),
        Value::Book(_) | Value::Other(_) => false,
    }
}

/// What stays of a mark in a page that can be a stranger's: places, an outline, and links
/// into the network.
pub(super) fn harmless(kind: &str, entries: &Entries) -> Option<Entries> {
    let kept = |keys: &[&str]| {
        let mut kept = entries.clone();
        kept.retain(|(key, value)| keys.contains(&&**key) && is_plain_value(value));
        kept
    };
    match kind {
        "DEST" => Some(kept(&["Dest", "View", "Page"])),
        "OUT" if get(entries, "Action").is_none() => Some(kept(&[
            "Title", "Level", "Count", "Dest", "View", "Page", "Color", "C", "F",
        ])),
        "ANN" => {
            let Some(Value::Book(action)) = get(entries, "Action") else {
                return None;
            };
            let kind = get(action, "Subtype").or(get(action, "S"));
            let (Some(Value::Name(kind)), Some(Value::Text(address))) = (kind, get(action, "URI"))
            else {
                return None;
            };
            let scheme = crate::source::scheme(address)?;
            let known = matches!(scheme.as_str(), "http" | "https" | "ftp" | "mailto");
            if kind != "URI" || !known {
                return None;
            }
            let action = vec![
                ("Subtype".to_owned(), Value::Name("URI".into())),
                ("URI".to_owned(), Value::Text(address.clone())),
            ];
            let mut entries = kept(&["Rect", "Border", "Color", "C"]);
            entries.push(("Subtype".into(), Value::Name("Link".into())));
            entries.push(("Action".into(), Value::Book(action)));
            Some(entries)
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Open,
    Close,
    BookOpen,
    BookClose,
    Name(String),
    Text(String),
    Word(String),
}

/// The deepest lists inside of lists that are read.
const DEEPEST: usize = 50;

fn is_plain(c: char) -> bool {
    !c.is_whitespace() && !"()<>[]{}/%".contains(c)
}

/// The words of the text. The error says what is wrong.
fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut chars = text.chars().peekable();
    let mut out = Vec::new();
    while let Some(c) = chars.next() {
        out.push(match c {
            c if c.is_whitespace() => continue,
            '[' => Token::Open,
            ']' => Token::Close,
            '<' if chars.next_if_eq(&'<').is_some() => Token::BookOpen,
            '>' if chars.next_if_eq(&'>').is_some() => Token::BookClose,
            '<' => {
                let digits: String = std::iter::from_fn(|| chars.next_if(|c| *c != '>')).collect();
                chars.next();
                let digits: Vec<_> = digits.chars().filter_map(|c| c.to_digit(16)).collect();
                let byte = |pair: &[u32]| pair[0] * 16 + pair.get(1).copied().unwrap_or(0);
                Token::Text(
                    digits
                        .chunks(2)
                        .filter_map(|p| char::from_u32(byte(p)))
                        .collect(),
                )
            }
            '/' => Token::Name(word(&mut chars)),
            '(' => Token::Text(string(&mut chars)?),
            c if is_plain(c) => Token::Word(c.to_string() + &word(&mut chars)),
            c => return Err(format!("unexpected '{c}'")),
        });
    }
    Ok(out)
}

fn word(chars: &mut Peekable<std::str::Chars<'_>>) -> String {
    std::iter::from_fn(|| chars.next_if(|c| is_plain(*c))).collect()
}

/// The rest of a string after its parenthesis.
fn string(chars: &mut Peekable<std::str::Chars<'_>>) -> Result<String, String> {
    let mut depth = 0;
    let mut out = String::new();
    while let Some(c) = chars.next() {
        match c {
            ')' if depth == 0 => return Ok(unescaped(&out)),
            '(' => depth += 1,
            ')' => depth -= 1,
            '\\' => {
                match chars.next() {
                    // The formatter's own name for a character.
                    Some('[') => {
                        out.push_str("\\[");
                        continue;
                    }
                    Some('n') => out.push('\n'),
                    Some('r') => out.push('\r'),
                    Some('t') => out.push('\t'),
                    Some('\n') | None => (),
                    Some(c @ '0'..='7') => {
                        let mut code = c as u32 - 48;
                        for _ in 0..2 {
                            let Some(c) = chars.next_if(|c| matches!(c, '0'..='7')) else {
                                break;
                            };
                            code = code * 8 + (c as u32 - 48);
                        }
                        out.extend(char::from_u32(code & 255));
                    }
                    Some(c) => out.push(c),
                }
                continue;
            }
            _ => (),
        }
        out.push(c);
    }
    Err("a string has no end".into())
}

/// Text with its `\[u2026]` and the like as characters.
fn unescaped(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("\\[") {
        let Some(end) = rest[at..].find(']') else {
            break;
        };
        out += &rest[..at];
        out += &bu_roff::character(&rest[at + 2..at + end]).unwrap_or_default();
        rest = &rest[at + end + 1..];
    }
    out + rest
}

/// The value that begins with this token.
fn value(
    token: Token,
    rest: &mut Peekable<std::vec::IntoIter<Token>>,
    depth: usize,
) -> Result<Value, String> {
    if depth > DEEPEST {
        return Err("its lists are too deep".into());
    }
    let ended = || "a list has no end".to_owned();
    Ok(match token {
        Token::Name(name) => Value::Name(name),
        Token::Text(text) => Value::Text(text),
        Token::Open => {
            let mut list = Vec::new();
            loop {
                match rest.next().ok_or_else(ended)? {
                    Token::Close => break Value::List(list),
                    token => list.push(value(token, rest, depth + 1)?),
                }
            }
        }
        Token::BookOpen => {
            let mut entries = Vec::new();
            loop {
                match rest.next().ok_or_else(ended)? {
                    Token::BookClose => break Value::Book(entries),
                    Token::Name(key) => {
                        let token = rest.next().ok_or_else(ended)?;
                        entries.push((key, value(token, rest, depth + 1)?));
                    }
                    _ => return Err("a name is expected".into()),
                }
            }
        }
        Token::Word(word) => match word.parse::<f64>() {
            Ok(n) if n.is_finite() => {
                let units = rest.next_if(|t| *t == Token::Word("u".into())).is_some();
                Value::Number(n, units)
            }
            _ => Value::Other(word),
        },
        Token::Close | Token::BookClose => return Err("a list ends that did not begin".into()),
    })
}

/// Keys and their values.
pub(super) type Entries = Vec<(String, Value)>;

pub(super) fn get<'a>(entries: &'a Entries, key: &str) -> Option<&'a Value> {
    entries.iter().rfind(|(k, _)| k == key).map(|(_, v)| v)
}

fn pairs(rest: &mut Peekable<std::vec::IntoIter<Token>>) -> Result<Entries, String> {
    let mut entries = Vec::new();
    while let Some(Token::Name(key)) = rest.next_if(|t| matches!(t, Token::Name(_))) {
        // The last name says what the list is for.
        if matches!(rest.peek(), None | Some(Token::Word(_)))
            && rest
                .peek()
                .is_none_or(|t| *t == Token::Word("pdfmark".into()))
        {
            entries.push((key, Value::Other(String::new())));
            break;
        }
        let token = rest.next().ok_or("a value is missing")?;
        entries.push((key, value(token, rest, 0)?));
    }
    Ok(entries)
}

/// `[ /Key value ... /KIND pdfmark`
pub(super) fn read(text: &str) -> Result<(String, Entries), String> {
    let mut rest = tokens(text)?.into_iter().peekable();
    if rest.next() != Some(Token::Open) {
        return Err("a list is expected".into());
    }
    let mut entries = pairs(&mut rest)?;
    match entries.pop() {
        Some((kind, Value::Other(none))) if none.is_empty() => Ok((kind, entries)),
        _ => Err("it does not say what it is for".into()),
    }
}

/// `/Key value ...`
pub(super) fn entries(text: &str) -> Result<Entries, String> {
    let mut rest = tokens(text)?.into_iter().peekable();
    let entries = pairs(&mut rest)?;
    match rest.next() {
        None => Ok(entries),
        Some(_) => Err("a name is expected".into()),
    }
}
