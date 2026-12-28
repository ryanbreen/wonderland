//! The directives of ngx_http_userid_module.
use super::*;
use crate::userid::{End, Mode};

pub fn userid(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let modes = [
        ("off", Mode::Off),
        ("log", Mode::Log),
        ("on", Mode::On),
        ("v1", Mode::V1),
    ];
    let mode = choice(&words[0], &modes)?;
    // The value of this one is asked for whether the configuration speaks of it or not.
    let reset = Value::parse(b"$uid_reset", &mut reader.names)?;
    reader.said().uid_reset = Some(reset);
    put(&mut reader.said().userid, "userid", mode)
}
/// A text, or nothing for "none".
pub fn or_none(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
    slot: Slot<Option<Rc<Vec<u8>>>>,
) -> Outcome {
    let text = (words[0] != b"none").then(|| Rc::new(words[0].clone()));
    put(slot(reader.said()), name, text)
}
pub fn expires(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let end = match &words[0][..] {
        b"max" => End::Max,
        b"off" => End::Session,
        word => match units::seconds(word) {
            Some(0) => End::Session,
            Some(time) => End::After(time),
            None => return Err("\"userid_expires\" directive invalid value".into()),
        },
    };
    put(&mut reader.said().userid_expires, "userid_expires", end)
}
pub fn mark(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let mark = match &words[0][..] {
        b"off" => None,
        [mark] if mark.is_ascii_alphanumeric() || *mark == b'=' => Some(*mark),
        _ => {
            return Err(
                "\"userid_mark\" directive value must be \"off\" or a single \
                        letter, digit or \"=\""
                    .into(),
            )
        }
    };
    put(&mut reader.said().userid_mark, "userid_mark", mark)
}
/// Each line adds to the one before it. "off" takes nothing away, as in the original.
pub fn flags(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let mut flags = reader.said().userid_flags.take().unwrap_or_default();
    for word in words {
        let is_new = match &word.to_ascii_lowercase()[..] {
            b"off" => true,
            b"secure" => !std::mem::replace(&mut flags.is_secure, true),
            b"httponly" => !std::mem::replace(&mut flags.is_http_only, true),
            site => {
                let sites = [
                    ("samesite=strict", "strict"),
                    ("samesite=lax", "lax"),
                    ("samesite=none", "none"),
                ];
                let site = choice(site, &sites).map_err(|_| wrong(word))?;
                // The first one counts.
                let is_new = flags.same_site.is_none();
                flags.same_site = flags.same_site.or(Some(site));
                is_new
            }
        };
        if !is_new {
            reader.warn(source, &format!("duplicate value \"{}\"", text(word)));
        }
    }
    reader.said().userid_flags = Some(flags);
    Ok(())
}
fn wrong(word: &[u8]) -> String {
    format!("invalid value \"{}\"", text(word))
}
