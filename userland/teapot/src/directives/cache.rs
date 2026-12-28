//! The directives of ngx_http_proxy_module for a cache.
use super::*;
use crate::{
    cache::{Pace, Plan},
    caching::{ALL, USUAL},
    limits::Use,
};

pub fn path(reader: &mut Reader<'_>, source: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let mut plan = Plan {
        protocol: of.protocol,
        name: Vec::new(),
        size: 0,
        path: reader.path(&words[0], false),
        levels: Vec::new(),
        uses_temp: true,
        inactive: Duration::from_secs(600),
        max_size: u64::MAX,
        min_free: 0,
        manager: Pace::default(),
        loader: Pace::default(),
    };
    while plan.path.len() > 1 && plan.path.ends_with(b"/") {
        plan.path.pop();
    }
    for word in &words[1..] {
        let shown = text(word);
        let end = word.iter().position(|byte| *byte == b'=');
        let (name, value) = word.split_at(end.map_or(word.len(), |end| end + 1));
        let wrong = || {
            let name = text(&name[..name.len() - 1]).into_owned();
            format!("invalid {name} value \"{shown}\"")
        };
        let count = || units::number(value).ok_or_else(wrong);
        let size = || units::offset(value).ok_or_else(wrong);
        let time = || units::time(value).ok_or_else(wrong);
        match name {
            b"levels=" => {
                let wrong = || format!("invalid \"levels\" \"{shown}\"");
                plan.levels.clear();
                for level in value
                    .split(|byte| *byte == b':')
                    .filter(|_| !value.is_empty())
                {
                    match level {
                        [digit @ (b'1' | b'2')] => plan.levels.push(usize::from(digit - b'0')),
                        _ => return Err(wrong().into()),
                    }
                }
                if plan.levels.len() > 3 {
                    return Err(wrong().into());
                }
            }
            b"use_temp_path=" => {
                plan.uses_temp = match value {
                    b"on" => true,
                    b"off" => false,
                    _ => return Err((wrong() + ", it must be \"on\" or \"off\"").into()),
                }
            }
            b"keys_zone=" => {
                let wrong = || format!("invalid keys zone size \"{shown}\"");
                let colon = value.iter().position(|byte| *byte == b':');
                let (zone, size) = value.split_at(colon.ok_or_else(wrong)?);
                let size = units::size(&size[1..]).ok_or_else(wrong)?;
                if size < 2 * 4096 {
                    return Err(format!("keys zone \"{shown}\" is too small").into());
                }
                (plan.name, plan.size) = (zone.into(), size as usize);
            }
            b"inactive=" => plan.inactive = time()?,
            b"max_size=" => plan.max_size = size()?,
            b"min_free=" => plan.min_free = size()?,
            b"manager_files=" => plan.manager.files = count()?,
            b"manager_sleep=" => plan.manager.sleep = time()?,
            b"manager_threshold=" => plan.manager.threshold = time()?,
            b"loader_files=" => plan.loader.files = count()?,
            b"loader_sleep=" => plan.loader.sleep = time()?,
            b"loader_threshold=" => plan.loader.threshold = time()?,
            _ => return Err(format!("invalid parameter \"{shown}\"").into()),
        }
    }
    if plan.name.is_empty() {
        return Err(format!("\"{}\" must have \"keys_zone\" parameter", of.name).into());
    }
    zone(reader, &plan.name, Some(plan.size), Use::Cache(of.protocol))?;
    if reader.caches.iter().any(|(own, _)| own.name == plan.name) {
        return Err(format!("duplicate zone \"{}\"", text(&plan.name)).into());
    }
    let place = source.place();
    if let Some((own, before)) = reader.caches.iter().find(|(own, _)| own.path == plan.path) {
        let path = text(&own.path);
        let text = format!("the same path name \"{path}\" used{before} and{place}");
        return Err(Fault::Placed(Level::Emerg, text));
    }
    reader.caches.push((plan, place));
    Ok(())
}
/// proxy_cache: a zone that can be made later, or a value that names one.
pub fn cache(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let value = match &words[0][..] {
        b"off" => Value::default(),
        word => {
            let value = Value::parse(word, &mut reader.names)?;
            if value.plain().is_some() {
                zone(reader, word, None, Use::Cache(of.protocol))?;
            }
            value
        }
    };
    let has_cache = !value.0.is_empty();
    put(&mut of.said(reader).cache, of.name, Some(value))?;
    match has_cache {
        true => keep(reader, of, Keeper::Cache),
        false => Ok(()),
    }
}
/// Have the answers in a cache or in files, and not both in one block.
fn keep(reader: &mut Reader<'_>, of: &Of<'_>, own: Keeper) -> Outcome {
    let (name, prefix) = (of.name, of.protocol.prefix());
    let other = match own {
        Keeper::Cache => "store",
        Keeper::File => "cache",
    };
    match &mut of.said(reader).keeper {
        Some(Some(known)) if *known != own => {
            let text = format!("\"{name}\" directive is incompatible with \"{prefix}_{other}\"");
            Err(text.into())
        }
        slot => {
            *slot = Some(Some(own));
            Ok(())
        }
    }
}
/// proxy_store: where answers become files.
pub fn store(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let stored = match &words[0][..] {
        b"off" => Stored::Nowhere,
        b"on" => Stored::Here,
        word => Stored::At(reader.path_value(word, false)?),
    };
    let is_off = matches!(stored, Stored::Nowhere);
    put(&mut of.said(reader).store, of.name, stored)?;
    match is_off {
        true => Ok(()),
        false => keep(reader, of, Keeper::File),
    }
}
pub fn valid(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let (word, codes) = words.split_last().ok_or("no time")?;
    let time = units::time(word);
    let time = time.ok_or_else(|| format!("invalid time value \"{}\"", text(word)))?;
    let list = Rc::make_mut(of.said(reader).cache_valid.get_or_insert_default());
    if codes.is_empty() {
        list.extend(USUAL.map(|code| (code..=code, time)));
    }
    for word in codes {
        let codes = match &word[..] {
            b"any" => ALL,
            word => {
                let code = units::number(word).filter(|code| (100..=599).contains(code));
                let code = code.ok_or_else(|| format!("invalid status \"{}\"", text(word)))? as u16;
                code..=code
            }
        };
        list.push((codes, time));
    }
    Ok(())
}
pub fn methods(reader: &mut Reader<'_>, source: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let known = ["GET", "HEAD", "POST"];
    let bits: Vec<_> = (0..3)
        .map(|bit| (known[bit].to_owned(), 1 << bit))
        .collect();
    let set = proxy::bits(reader, source, words, &bits)? | 3;
    let list = (0..3).filter(|bit| set >> bit & 1 != 0);
    let list = list.map(|bit| known[bit].as_bytes().to_vec()).collect();
    put(&mut of.said(reader).cache_methods, of.name, Rc::new(list))
}
pub fn use_stale(
    reader: &mut Reader<'_>,
    source: &Source,
    words: Words<'_>,
    of: &Of<'_>,
) -> Outcome {
    let set = proxy::bits(reader, source, words, &proxy::kinds(of.protocol))?;
    proxy::add(&mut of.said(reader).cache_use_stale, set);
    Ok(())
}
/// Values of which one that is neither empty nor "0" is enough.
pub fn values(
    reader: &mut Reader<'_>,
    words: Words<'_>,
    of: &Of<'_>,
    part: Part<Rc<Vec<Value>>>,
) -> Outcome {
    for word in words {
        let value = Value::parse(word, &mut reader.names)?;
        Rc::make_mut(part(of.said(reader)).get_or_insert_default()).push(value);
    }
    Ok(())
}
