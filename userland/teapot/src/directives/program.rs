//! The directives that name a server which speaks another protocol than HTTP/1.1, and those that
//! say what an application hears.
use super::*;
use crate::{
    cgi::Param,
    proxy::{has_variables, Pass, To, Url},
};

/// fastcgi_pass, uwsgi_pass, scgi_pass, grpc_pass, and memcached_pass.
pub fn pass(reader: &mut Reader<'_>, source: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    if proxy::is_double(&reader.nodes[reader.at], of.protocol) {
        return Err(duplicate(of.name).into());
    }
    let word = &words[0];
    let is_memcached = of.protocol == Protocol::Memcached;
    let (value, key) = match is_memcached {
        // It takes a dollar sign as it stands.
        true => {
            let key = Value::parse(b"$memcached_key", &mut reader.names)?;
            (Value::text(word), Some(key))
        }
        false => (Value::parse(word, &mut reader.names)?, None),
    };
    let (address, is_safe) = of.protocol.without_scheme(word);
    let to = match has_variables(&value) {
        true => To::Open(value),
        false => proxy::want(reader, source, Url::of_program(address)?, of.protocol),
    };
    let node = &mut reader.nodes[reader.at];
    node.maker = None;
    node.pass = Some(Rc::new(Pass {
        to,
        protocol: of.protocol,
        is_safe,
        url: word.clone(),
        uri: None,
        prefix: 0,
        location: Vec::new(),
        key,
    }));
    Ok(())
}
pub fn param(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let needs_value = match words.get(2) {
        None => false,
        Some(word) if word == b"if_not_empty" => true,
        Some(word) => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
    };
    let param = Param {
        name: words[0].clone(),
        value: Value::parse(&words[1], &mut reader.names)?,
        needs_value,
    };
    proxy::push(&mut of.said(reader).param, param)
}
/// uwsgi_modifier1 and uwsgi_modifier2.
pub fn modifier(name: &str, words: Words<'_>) -> Result<u8, String> {
    let number = proxy::number(name, &words[0])?;
    u8::try_from(number).map_err(|_| "value must be between 0 and 255".into())
}
/// The last one of a block counts. Names that it gives to its groups are not variables.
pub fn split_path_info(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let pattern = Pattern::new(&words[0], false, &mut value::Names::default())?;
    if pattern.count() != 2 {
        return Err(format!("pattern \"{}\" must have 2 captures", text(&words[0])).into());
    }
    reader.said().fastcgi_split_path_info = Some(Some(pattern));
    Ok(())
}
