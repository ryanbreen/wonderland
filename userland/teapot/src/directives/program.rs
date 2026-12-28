//! The directives that name a server which speaks another protocol than HTTP/1.1, and those that
//! say what an application hears.
use super::*;
use crate::{
    fastcgi::Param,
    proxy::{has_variables, Pass, To, Url},
};

/// fastcgi_pass and grpc_pass. The scheme may be missing.
pub fn pass(reader: &mut Reader<'_>, source: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    if proxy::is_double(&reader.nodes[reader.at], of.protocol) {
        return Err(duplicate(of.name).into());
    }
    let word = &words[0];
    let value = Value::parse(word, &mut reader.names)?;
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
/// The last one of a block counts. Names that it gives to its groups are not variables.
pub fn split_path_info(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let pattern = Pattern::new(&words[0], false, &mut value::Names::default())?;
    if pattern.count() != 2 {
        return Err(format!("pattern \"{}\" must have 2 captures", text(&words[0])).into());
    }
    reader.said().fastcgi_split_path_info = Some(Some(pattern));
    Ok(())
}
