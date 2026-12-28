//! The directives of ngx_http_charset_module.
use super::*;
use crate::charset::{is_utf8, Table};

/// charset or source_charset. Only the first of them knows "off".
pub fn charset(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let value = match &words[0][..] {
        b"off" => None,
        word => Some(Value::parse(word, &mut reader.names)?),
    };
    put(&mut reader.said().charset, "charset", value)
}
pub fn source(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let value = Value::parse(&words[0], &mut reader.names)?;
    put(
        &mut reader.said().source_charset,
        "source_charset",
        Some(value),
    )
}

/// One or more bytes in hexadecimal digits.
fn bytes(word: &[u8]) -> Option<Vec<u8>> {
    let digit = |byte: &u8| char::from(*byte).to_digit(16).map(|digit| digit as u8);
    let digits: Vec<u8> = word.iter().map(digit).collect::<Option<_>>()?;
    let pairs = digits.chunks_exact(2);
    let is_whole = pairs.remainder().is_empty() && !digits.is_empty();
    is_whole.then(|| pairs.map(|pair| pair[0] << 4 | pair[1]).collect())
}
pub fn map(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let [from, to] = words else {
        return Ok(());
    };
    let between = || format!("between \"{}\" and \"{}\"", text(from), text(to));
    if from.eq_ignore_ascii_case(to) {
        let both = format!("\"{}\" and \"{}\"", text(from), text(to));
        return Err(format!("\"charset_map\" between the same charsets {both}").into());
    }
    if reader
        .charsets
        .iter()
        .any(|own| own.joins(from, to).is_some())
    {
        return Err(format!("duplicate \"charset_map\" {}", between()).into());
    }
    let mut table = Table::new(from, to);
    let is_wide = is_utf8(to);
    reader.read(source, true, &mut |_, _, words, end| {
        if end == End::Open {
            return Err("unexpected \"{\"".into());
        }
        let [byte, to] = words else {
            return Err("invalid parameters number".into());
        };
        let wrong = |word: &[u8]| format!("invalid value \"{}\"", text(word));
        // One digit alone is a byte, too.
        let one = |word: &[u8]| match word {
            [digit] => bytes(&[b'0', *digit]),
            word => bytes(word).filter(|bytes| bytes.len() == 1),
        };
        let byte = one(byte).ok_or_else(|| wrong(byte))?[0];
        let to = match is_wide {
            true => bytes(to).filter(|bytes| bytes.len() > 1),
            false => one(to),
        }
        .ok_or_else(|| wrong(to))?;
        table.add(byte, to);
        Ok(())
    })?;
    reader.charsets.push(table);
    Ok(())
}
/// Whether there is a table for each place with two sets that are known by now.
pub fn check(reader: &Reader<'_>) -> Result<(), String> {
    for node in &reader.nodes {
        let settings = &node.settings;
        let plain = |value: &Option<Value>| value.as_ref()?.plain().map(<[u8]>::to_vec);
        let (Some(from), Some(to)) = (plain(&settings.source_charset), plain(&settings.charset))
        else {
            continue;
        };
        let is_known = from.eq_ignore_ascii_case(&to)
            || reader
                .charsets
                .iter()
                .any(|own| own.joins(&from, &to).is_some());
        if !is_known {
            let both = format!("\"{}\" and \"{}\"", text(&from), text(&to));
            return Err(format!("no \"charset_map\" between the charsets {both}"));
        }
    }
    Ok(())
}
