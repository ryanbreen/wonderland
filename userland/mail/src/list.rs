//! Lists of messages, as the user names them: `1 3-5`, `$`, `*`, `:n`, `/subject`, or a sender.
use crate::{
    mailbox::Mailbox,
    mime::value_of,
    text::{bare, contains, shown, Parts},
};
use bu_locale::charset::Charset;
use std::collections::BTreeSet;

/// Which messages a command is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Which {
    Present,
    Deleted,
}
impl Which {
    pub fn fits(self, mailbox: &Mailbox, index: usize) -> bool {
        mailbox.messages[index].is_deleted == (self == Self::Deleted)
    }
}

pub struct View<'a> {
    pub mailbox: &'a Mailbox,
    pub dot: usize,
    /// `/FIELD:TEXT` looks in a field of the header.
    pub searches_fields: bool,
    /// The character set of the user's words.
    pub set: Charset,
}

/// The sender's address, from the header or else from the envelope line.
pub fn sender(message: &[u8]) -> Vec<u8> {
    let parts = Parts::of(message);
    let own = parts.field("From").map(|from| bare(&from)).filter(|from| !from.is_empty());
    own.unwrap_or_else(|| crate::text::envelope(parts.envelope).map_or_else(Vec::new, |(from, _)| from.to_vec()))
}

impl View<'_> {
    /// The messages of a list, in the order of the mailbox. Without a list it is the current
    /// one, the next one that fits, or else the last one before it.
    pub fn select(&self, list: &[u8], which: Which) -> Result<Vec<usize>, String> {
        let count = self.mailbox.messages.len();
        let fits = |index: &usize| which.fits(self.mailbox, *index);
        let words = tokens(list)?;
        if count == 0 {
            return Err("No applicable messages".into());
        }
        if words.is_empty() {
            let near = (self.dot..count).find(fits).or_else(|| (0..self.dot.min(count)).rev().find(fits));
            return near.map(|index| vec![index]).ok_or_else(|| "No applicable messages".into());
        }
        let (mut found, mut conditions, mut named) = (BTreeSet::new(), Vec::new(), false);
        for word in &words {
            if let Some(letters) = word.strip_prefix(b":") {
                conditions.push((word, letters));
                if letters.is_empty() || letters.iter().any(|c| !b"dnoru".contains(c)) {
                    return Err(format!("Unknown colon modifier \"{}\"", shown(word)));
                }
                continue;
            }
            named = true;
            if let Some((first, last)) = self.range(word, which)? {
                found.extend((first..=last).filter(fits));
                continue;
            }
            let matches: Vec<_> = (0..count).filter(fits).filter(|index| self.matches(*index, word)).collect();
            if matches.is_empty() {
                return Err(format!("No applicable messages from {{{}}}", shown(word)));
            }
            found.extend(matches);
        }
        if !named {
            // `:d` finds deleted messages for a command that is for the others, to no use.
            found.extend((0..count).filter(fits));
        }
        found.retain(|index| {
            let message = &self.mailbox.messages[*index];
            conditions.iter().flat_map(|(_, letters)| letters.iter()).all(|letter| match letter {
                b'd' => message.is_deleted,
                b'n' => message.is_new && !message.is_read,
                b'o' => !message.is_new,
                b'r' => message.is_read,
                _ => !message.is_read,
            })
        });
        match conditions.first() {
            Some((word, _)) if found.is_empty() => Err(format!("No messages satisfy {}", shown(word))),
            _ if found.is_empty() => Err("No applicable messages.".into()),
            _ => Ok(found.into_iter().collect()),
        }
    }
    /// The ends of `N`, `N-M`, and the like, or nothing if the word is a name.
    fn range(&self, word: &[u8], which: Which) -> Result<Option<(usize, usize)>, String> {
        let last = self.mailbox.messages.len() - 1;
        if word == b"*" {
            return Ok(Some((0, last)));
        }
        let place = |text: &[u8]| -> Result<Option<usize>, String> {
            Ok(Some(match text {
                b"$" => (0..=last).rev().find(|index| which.fits(self.mailbox, *index)).unwrap_or(last),
                b"^" => (0..=last).find(|index| which.fits(self.mailbox, *index)).unwrap_or(0),
                b"." => self.dot,
                _ if text.is_empty() || !text.iter().all(u8::is_ascii_digit) => return Ok(None),
                _ => {
                    let number = std::str::from_utf8(text).ok().and_then(|text| text.parse::<usize>().ok());
                    match number {
                        Some(number) if (1..=last + 1).contains(&number) => number - 1,
                        _ => return Err(format!("{}: Invalid message number", shown(text))),
                    }
                }
            }))
        };
        if let Some(index) = place(word)? {
            return match which.fits(self.mailbox, index) {
                true => Ok(Some((index, index))),
                false => Err(format!("{}: Inappropriate message", index + 1)),
            };
        }
        if let Some(steps) = steps(word) {
            return self.step(steps, which).map(|index| Some((index, index)));
        }
        let Some(at) = word.iter().position(|c| *c == b'-') else { return Ok(None) };
        let (first, end) = (place(&word[..at]), &word[at + 1..]);
        // A name can have a hyphen too, so both ends have to be places.
        let end = if end.is_empty() { Ok(Some(last)) } else { place(end) };
        match (first, end) {
            (Ok(Some(first)), Ok(Some(end))) => Ok(Some((first.min(end), first.max(end)))),
            (Ok(None), _) | (_, Ok(None)) => Ok(None),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }
    /// Go forward or back from the current message, past those that do not fit.
    pub fn step(&self, steps: isize, which: Which) -> Result<usize, String> {
        let fits = |index: &usize| which.fits(self.mailbox, *index);
        let many = steps.unsigned_abs().saturating_sub(1);
        if steps < 0 {
            let before = (0..self.dot.min(self.mailbox.messages.len())).rev().filter(fits).nth(many);
            return before.ok_or_else(|| "Referencing before 1".into());
        }
        let after = (self.dot + 1..self.mailbox.messages.len()).filter(fits).nth(many);
        after.ok_or_else(|| "Referencing beyond EOF".into())
    }
    fn matches(&self, index: usize, word: &[u8]) -> bool {
        let text = self.mailbox.text(index);
        let Some(wanted) = word.strip_prefix(b"/") else { return contains(&sender(text), word) };
        let parts = Parts::of(text);
        let has = |field: &str, wanted: &[u8]| value_of(&parts, field, self.set).is_some_and(|value| contains(&value, wanted));
        let colon = wanted.iter().position(|c| *c == b':').filter(|_| self.searches_fields);
        let (field, wanted) = colon.map_or((&b""[..], wanted), |at| (&wanted[..at], &wanted[at + 1..]));
        match field {
            b"" => has("Subject", wanted),
            b"to" => ["To", "Cc", "Bcc"].iter().any(|field| has(field, wanted)),
            _ => std::str::from_utf8(field).is_ok_and(|field| has(field, wanted)),
        }
    }
}
/// `+`, `-`, `+N`, and `-N`.
pub fn steps(word: &[u8]) -> Option<isize> {
    let (sign, number) = word.split_first()?;
    let sign = match sign {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    if number.is_empty() {
        return Some(sign);
    }
    let number = number.iter().all(u8::is_ascii_digit).then(|| std::str::from_utf8(number).ok()?.parse::<isize>().ok());
    number.flatten().filter(|number| *number > 0).map(|number| number * sign)
}
/// Cut a list at its blanks and commas, with quotes for a subject or a name with blanks.
fn tokens(list: &[u8]) -> Result<Vec<Vec<u8>>, String> {
    let (mut all, mut one, mut quote) = (Vec::new(), None::<Vec<u8>>, None);
    for &c in list {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => one.get_or_insert_default().push(c),
            None if c == b'"' || c == b'\'' => {
                one.get_or_insert_default();
                quote = Some(c);
            }
            None if c.is_ascii_whitespace() || c == b',' => all.extend(one.take()),
            None => one.get_or_insert_default().push(c),
        }
    }
    if let Some(open) = quote {
        return Err(format!("Missing {}", char::from(open)));
    }
    all.extend(one);
    Ok(all)
}
/// Whether a word can only be a part of a list, and not the start of a command.
pub fn is_place(word: &[u8]) -> bool {
    matches!(word, b"$" | b"." | b"^" | b"*" | b"+" | b"-")
        || word.starts_with(b":")
        || word.first().is_some_and(u8::is_ascii_digit)
            && word.iter().all(|c| c.is_ascii_digit() || b"-$.,".contains(c))
        || steps(word).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_name_messages() {
        let path = std::env::temp_dir().join(format!("mail-list-{}", std::process::id()));
        let mut text = String::new();
        for (from, subject, status) in
            [("ann@x", "One day", ""), ("ben@x", "two", "Status: O\n"), ("cat@y", "three", "Status: RO\n"), ("Dan-1", "4", "")]
        {
            text += &format!("From {from} Mon Dec 28 09:15:00 2026\nTo: me-{from}\nSubject: {subject}\n{status}\nx\n\n");
        }
        std::fs::write(&path, text).unwrap();
        let mut mailbox = Mailbox::open(&path, Vec::new(), Vec::new(), false, &std::env::temp_dir()).unwrap();
        std::fs::remove_file(&path).unwrap();
        mailbox.messages[3].is_deleted = true;
        let view = View { mailbox: &mailbox, dot: 1, searches_fields: true, set: Charset::Utf8 };
        for (list, wanted) in [
            ("", "2"),
            ("1 3", "1 3"),
            ("3,1", "1 3"),
            ("1-2", "1 2"),
            ("2-1", "1 2"),
            ("2-", "2 3"),
            ("*", "1 2 3"),
            ("$", "3"),
            ("^-.", "1 2"),
            ("+", "3"),
            ("-1", "1"),
            (":n", "1"),
            (":u", "1 2"),
            (":u :o", "2"),
            ("* :r", "3"),
            ("@X", "1 2"),
            ("/day", "1"),
            ("'/one day' ben", "1 2"),
            ("/:two", "2"),
            ("/to:cat@", "3"),
            ("+2", "Referencing beyond EOF"),
            ("4", "4: Inappropriate message"),
            ("7", "7: Invalid message number"),
            ("dan-1", "No applicable messages from {dan-1}"),
            (":d", "No messages satisfy :d"),
            (":x", "Unknown colon modifier \":x\""),
            ("'a", "Missing '"),
        ] {
            let found = view.select(list.as_bytes(), Which::Present).map(|found| {
                found.iter().map(|index| (index + 1).to_string()).collect::<Vec<_>>().join(" ")
            });
            assert_eq!(found.unwrap_or_else(|e| e), wanted, "{list}");
        }
        assert_eq!(view.select(b"", Which::Deleted), Ok(vec![3]));
        assert_eq!(view.select(b"2-$", Which::Deleted), Ok(vec![3]));
    }
}
