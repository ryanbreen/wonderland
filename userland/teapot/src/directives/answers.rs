//! The directives of ngx_http_secure_link_module, ngx_http_split_clients_module, and of those that
//! make answers of their own.
use super::*;
use crate::split::Shares;

/// Make the answer of a location in this way. The last one of all that make one counts.
pub fn makes(reader: &mut Reader<'_>, maker: Maker) -> Outcome {
    let node = &mut reader.nodes[reader.at];
    (node.maker, node.pass) = (Some(maker), None);
    Ok(())
}

const MIXED: &str =
    "\"secure_link_secret\" cannot be mixed with \"secure_link\" and \"secure_link_md5\"";

/// secure_link or secure_link_md5. A word of the block around it does not count beside them.
pub fn link(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
    slot: Slot<Option<Value>>,
) -> Outcome {
    let value = Value::parse(&words[0], &mut reader.names)?;
    let said = reader.said();
    if let Some(Some(_)) = said.secure_link_secret {
        return Err(MIXED.into());
    }
    said.secure_link_secret = Some(None);
    put(slot(said), name, Some(value))
}
pub fn link_word(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let said = reader.said();
    if said.secure_link.is_some() || said.secure_link_md5.is_some() {
        return Err(MIXED.into());
    }
    let word = Some(words[0].clone());
    put(&mut said.secure_link_secret, "secure_link_secret", word)
}

pub fn split_clients(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let of = Value::parse(&words[0], &mut reader.names)?;
    let name = variable_name(&words[1])?.to_vec();
    let mut shares = Shares::default();
    reader.read(source, true, &mut |_, _, words, end| {
        if end == End::Open {
            return Err("unexpected \"{\"".into());
        }
        match words {
            [word, value] => Ok(shares.add(word, value.clone())?),
            _ => Err("invalid number of the split_clients parameters".into()),
        }
    })?;
    shares.check()?;
    let number = reader.maps.len();
    reader.names.define(&name, value::Source::Map(number))?;
    reader.maps.push(Lookup::Split(of, shares));
    Ok(())
}

/// The methods that write and delete files. More lines name more of them.
pub fn dav_methods(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let mut methods = reader.said().dav_methods.unwrap_or(0);
    for word in words {
        let method = choice(word, &crate::dav::METHODS)?;
        if methods & method != 0 {
            let text = format!("duplicate value \"{}\"", text(word));
            reader.warn(source, &text);
        }
        methods |= method;
    }
    reader.said().dav_methods = Some(methods);
    Ok(())
}
/// The mode of a new file. Its owner can write to it where nothing is said of the owner.
pub fn access(words: Words<'_>) -> Result<u32, String> {
    let (mut mode, mut has_user) = (0, false);
    for word in words {
        let wrong = || format!("invalid value \"{}\"", text(word));
        let end = word.iter().position(|byte| *byte == b':');
        let (who, what) = word.split_at(end.ok_or_else(wrong)?);
        let rights = match what {
            b":r" => 0o4,
            b":rw" => 0o6,
            _ => return Err(wrong()),
        };
        mode |= match who {
            b"user" => rights << 6,
            b"group" => rights << 3,
            b"all" => rights,
            _ => return Err(wrong()),
        };
        has_user |= who == b"user";
    }
    Ok(if has_user { mode } else { mode | 0o600 })
}
