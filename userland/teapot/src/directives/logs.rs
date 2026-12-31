//! The directives of the logs.
use super::*;
use crate::{
    log::{Cache, Escape, Format, Held, STDERR},
    recent::Recent,
    syslog::Remote,
};
use std::cell::RefCell;

/// The sizes that a log in memory can have.
const LEAST: u64 = 4096;
const MOST: u64 = 1 << 30;

pub fn error_log(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let level = match words {
        [_] => Level::Error,
        [_, name] => Level::ALL
            .iter()
            .find(|(known, _)| name == known.as_bytes())
            .map(|(_, level)| *level)
            .ok_or_else(|| format!("invalid log level \"{}\"", text(name)))?,
        [_, _, more, ..] => return Err(format!("invalid log level \"{}\"", text(more)).into()),
        [] => return Ok(()),
    };
    let file = match &words[0][..] {
        b"stderr" => STDERR,
        word => {
            if let Some(to) = word.strip_prefix(b"syslog:") {
                reader.logs.add_syslog(Remote::parse(to, &reader.host)?)
            } else if let Some(size) = word.strip_prefix(b"memory:") {
                let known = units::size(size).filter(|size| (LEAST..=MOST).contains(size));
                let wrong = || format!("invalid buffer size \"{}\"", text(size));
                reader.logs.add_memory(known.ok_or_else(wrong)? as usize)
            } else {
                let path = reader.path(word, false);
                reader.logs.add(&path)
            }
        }
    };
    let slot = match reader.place {
        MAIN => &mut reader.main.error_log,
        _ => &mut reader.nodes[reader.at].said.error_log,
    };
    let mut logs: Vec<_> = slot.take().map_or(Vec::new(), |logs| logs.to_vec());
    logs.push((file, level));
    *slot = Some(Rc::new(logs));
    Ok(())
}
pub fn log_format(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = &words[0];
    if reader.formats.iter().any(|format| format.name == *name) {
        return Err(format!("duplicate \"log_format\" name \"{}\"", text(name)).into());
    }
    let (escape, words) = match words[1].strip_prefix(b"escape=") {
        Some(b"default") => (Escape::Default, &words[2..]),
        Some(b"json") => (Escape::Json, &words[2..]),
        Some(b"none") => (Escape::Nothing, &words[2..]),
        Some(way) => return Err(format!("unknown log format escaping \"{}\"", text(way)).into()),
        None => (Escape::Default, &words[1..]),
    };
    let value = Value::parse(&words.concat(), &mut reader.names)?;
    reader.formats.push(Rc::new(Format {
        name: name.clone(),
        escape,
        value,
    }));
    Ok(())
}
pub fn access_log(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    // Only http has a format that is always there.
    let is_other = reader.world != World::Http;
    if is_other && words.len() == 1 && words[0] != b"off" {
        return Err("log format is not specified".into());
    }
    let said = reader.said().access_log.take();
    let mut logs = said.map_or(Vec::new(), |logs| Rc::try_unwrap(logs).unwrap_or_default());
    if words == [b"off"] {
        reader.said().access_log = Some(Rc::default());
        return Ok(());
    }
    let path = &words[0];
    let remote = path.strip_prefix(b"syslog:");
    let mut log = AccessLog {
        file: match remote {
            Some(to) => LogTarget::File(reader.logs.add_syslog(Remote::parse(to, &reader.host)?)),
            None if path.contains(&b'$') => LogTarget::Named(reader.path_value(path, false)?),
            None => LogTarget::File(reader.logs.add(&reader.path(path, false))),
        },
        format: match reader.formats.first() {
            Some(format) => Rc::clone(format),
            None => Err(format!("unknown log format \"{}\"", text(&words[1])))?,
        },
        only: None,
    };
    let (mut size, mut flush, mut level) = (None, None, None);
    for (place, word) in words.iter().enumerate().skip(1) {
        if let Some(digits) = word.strip_prefix(b"buffer=") {
            let known = units::size(digits).filter(|size| *size > 0);
            let wrong = || format!("invalid buffer size \"{}\"", text(digits));
            size = Some(known.ok_or_else(wrong)? as usize);
        } else if let Some(time) = word.strip_prefix(b"flush=") {
            let time = units::time(time).filter(|time| !time.is_zero());
            flush =
                Some(time.ok_or_else(|| format!("invalid flush time \"{}\"", text(&word[6..])))?);
        } else if let Some(value) = word.strip_prefix(b"if=") {
            log.only = Some(Value::parse(value, &mut reader.names)?);
        } else if place > 1 && (word == b"gzip" || word.starts_with(b"gzip=")) {
            let digits = word.strip_prefix(b"gzip=").unwrap_or(b"1");
            let known = units::number(digits).filter(|level| (1..=9).contains(level));
            let wrong = || format!("invalid compression level \"{}\"", text(digits));
            level = Some(known.ok_or_else(wrong)? as u8);
        } else if place == 1 {
            let format = reader.formats.iter().find(|format| format.name == *word);
            log.format = format
                .ok_or_else(|| format!("unknown log format \"{}\"", text(word)))?
                .clone();
        } else {
            return Err(format!("invalid parameter \"{}\"", text(word)).into());
        }
    }
    if level.is_some() {
        size = size.or(Some(1 << 16));
    }
    if flush.is_some() && size.is_none() {
        return Err(format!("no buffer is defined for access_log \"{}\"", text(path)).into());
    }
    if let Some(size) = size {
        let held = Held { size, flush, level };
        match log.file {
            LogTarget::Named(_) => return Err("buffered logs cannot have variables in name".into()),
            LogTarget::File(_) if remote.is_some() => {
                return Err("logs to syslog cannot be buffered".into())
            }
            LogTarget::File(file) => reader.logs.hold(file, held).map_err(|()| {
                let shown = text(path);
                format!("access_log \"{shown}\" already defined with conflicting parameters")
            })?,
        }
    }
    logs.push(log);
    reader.said().access_log = Some(Rc::new(logs));
    Ok(())
}

/// off, or max=N with inactive=TIME, min_uses=N, and valid=TIME.
pub fn open_log_file_cache(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "open_log_file_cache";
    let (mut most, mut inactive) = (None, Duration::from_secs(10));
    let (mut valid, mut least) = (Duration::from_secs(60), 1);
    let mut is_off = false;
    for word in words {
        let wrong = || format!("invalid \"{name}\" parameter \"{}\"", text(word));
        if let Some(digits) = word.strip_prefix(b"max=") {
            most = Some(units::number(digits).ok_or_else(wrong)? as usize);
        } else if let Some(time) = word.strip_prefix(b"inactive=") {
            inactive = units::time(time).ok_or_else(wrong)?;
        } else if let Some(digits) = word.strip_prefix(b"min_uses=") {
            least = units::number(digits).ok_or_else(wrong)?;
        } else if let Some(time) = word.strip_prefix(b"valid=") {
            valid = units::time(time).ok_or_else(wrong)?;
        } else if word == b"off" {
            is_off = true;
        } else {
            return Err(wrong().into());
        }
    }
    let most = most.filter(|most| *most > 0);
    let cache = match (is_off, most) {
        (true, _) => None,
        (false, Some(most)) => Some(Rc::new(Cache {
            valid,
            least,
            files: RefCell::new(Recent::new(most, inactive)),
        })),
        (false, None) => return Err(format!("\"{name}\" must have \"max\" parameter").into()),
    };
    put(&mut reader.said().open_log_file_cache, name, cache)
}
