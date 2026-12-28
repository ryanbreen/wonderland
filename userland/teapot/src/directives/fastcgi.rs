//! The directives of ngx_http_fastcgi_module that no other kind of server has.
use super::*;
use crate::{
    fastcgi::Param,
    proxy::{has_variables, Pass, To, Url},
};

pub fn pass(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    if proxy::is_double(&reader.nodes[reader.at], Protocol::FastCgi) {
        return Err(duplicate("fastcgi_pass").into());
    }
    let word = &words[0];
    let value = Value::parse(word, &mut reader.names)?;
    let to = match has_variables(&value) {
        true => To::Open(value),
        false => proxy::want(reader, source, Url::of_program(word)?, Protocol::FastCgi),
    };
    let node = &mut reader.nodes[reader.at];
    node.maker = None;
    node.pass = Some(Rc::new(Pass {
        to,
        protocol: Protocol::FastCgi,
        is_safe: false,
        url: word.clone(),
        uri: None,
        prefix: 0,
        location: Vec::new(),
    }));
    Ok(())
}
pub fn param(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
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
    proxy::push(&mut reader.said().fastcgi_param, param)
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
