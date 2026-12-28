//! The directives about how files are opened and read.
use super::{process::DEFAULT, *};
use crate::{opened::Links, recent::Recent};
use std::cell::RefCell;

/// off, or max=N with inactive=TIME.
pub fn open_file_cache(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "open_file_cache";
    let (mut most, mut inactive, mut is_off) = (None, Duration::from_secs(60), false);
    for word in words {
        let wrong = || format!("invalid \"{name}\" parameter \"{}\"", text(word));
        if let Some(digits) = word.strip_prefix(b"max=") {
            let known = units::number(digits).filter(|most| *most > 0);
            most = Some(known.ok_or_else(wrong)? as usize);
        } else if let Some(time) = word.strip_prefix(b"inactive=") {
            inactive = units::time(time).ok_or_else(wrong)?;
        } else if word == b"off" {
            is_off = true;
        } else {
            return Err(wrong().into());
        }
    }
    let cache = match (is_off, most) {
        (true, _) => None,
        (false, Some(most)) => Some(Rc::new(RefCell::new(Recent::new(most, inactive)))),
        (false, None) => return Err(format!("\"{name}\" must have the \"max\" parameter").into()),
    };
    put(&mut reader.said().open_file_cache, name, cache)
}
/// off, or on or if_not_owner with from=PART.
pub fn disable_symlinks(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "disable_symlinks";
    let (mut kind, mut from) = (None, None);
    for word in words {
        let known = match &word[..] {
            b"off" => None,
            b"on" => Some(false),
            b"if_not_owner" => Some(true),
            word => match word.strip_prefix(b"from=") {
                Some(b"") => continue,
                Some(part) => {
                    from = Some(Value::parse(part, &mut reader.names)?);
                    continue;
                }
                None => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
            },
        };
        if kind.replace(known).is_some() {
            let both = [text(&words[0]), text(&words[1])].join(" ");
            return Err(format!("duplicate parameters \"{both}\"").into());
        }
    }
    let links = match (kind, words.len()) {
        (None, _) => {
            let text =
                format!("\"{name}\" must have \"off\", \"on\" or \"if_not_owner\" parameter");
            return Err(text.into());
        }
        (Some(None), 2..) => return Err("\"from=\" cannot be used with \"off\" parameter".into()),
        (Some(None), _) => None,
        (Some(Some(is_by_owner)), _) => Some(Rc::new(Links { is_by_owner, from })),
    };
    put(&mut reader.said().disable_symlinks, name, links)
}
pub fn directio(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let size = match &words[0][..] {
        b"off" => None,
        word => Some(units::offset(word).ok_or_else(|| invalid("directio"))?),
    };
    put(&mut reader.said().directio, "directio", size)
}
/// What is read has blocks of this size, or of the 4 KiB that every disk takes.
pub fn directio_alignment(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "directio_alignment";
    let size = units::offset(&words[0]).ok_or_else(|| invalid(name))?;
    let size = size.clamp(4096, 1 << 24).next_power_of_two() as usize;
    put(&mut reader.said().directio_alignment, name, size)
}
/// off, or threads with a pool, whose name can have variables. On, the way of the FreeBSD
/// kernel, is on no system that this program is for.
pub fn aio(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let pool = match &words[0][..] {
        b"off" => None,
        b"on" => return Err("\"aio on\" is unsupported on this platform".into()),
        b"threads" => Some(Value::parse(DEFAULT, &mut reader.names)?),
        word => match word.strip_prefix(b"threads=") {
            Some(name) => Some(Value::parse(name, &mut reader.names)?),
            None => return Err(invalid("aio").into()),
        },
    };
    if let Some(name) = pool.as_ref().and_then(Value::plain) {
        reader.pools.push((name.to_vec(), source.place()));
    }
    put(&mut reader.said().aio, "aio", pool)
}
