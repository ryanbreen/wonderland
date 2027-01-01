//! The directives about the processes themselves, many of which have nothing to do here.
use super::*;

/// One that comes once and has nothing to do. Its word still has to be right.
pub fn once(
    reader: &mut Reader<'_>,
    name: &'static str,
    words: Words<'_>,
    check: fn(&[u8]) -> Result<(), String>,
) -> Outcome {
    let own = (reader.at, name);
    if reader.idle.contains(&own) {
        return Err(duplicate(name).into());
    }
    check(&words[0])?;
    reader.idle.push(own);
    Ok(())
}
/// The size of a pool of memory.
pub fn pool(reader: &mut Reader<'_>, name: &'static str, words: Words<'_>) -> Outcome {
    let size = units::size(&words[0]).ok_or_else(|| invalid(name))?;
    once(reader, name, words, |_| Ok(()))?;
    match size {
        ..112 => Err("the pool size must be no less than 112".into()),
        size if size % 16 != 0 => Err("the pool size must be a multiple of 16".into()),
        _ => Ok(()),
    }
}
/// Modules are a part of this program. Of those that it has as a whole, not even the file has to
/// be there. What another one would bring stops the start where its first directive is.
pub fn load_module(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let path = reader.path(&words[0], false);
    let name = path.rsplit(|byte| *byte == b'/').next();
    let ours = [
        &b"ngx_stream_module.so"[..],
        b"ngx_mail_module.so",
        b"ngx_http_image_filter_module.so",
        b"ngx_http_xslt_filter_module.so",
    ];
    if name.is_some_and(|name| ours.contains(&name)) {
        return Ok(());
    }
    let shown = text(&path);
    if let Err(error) = std::fs::File::open(OsStr::from_bytes(&path)) {
        let why = match error.raw_os_error() {
            Some(2) => "cannot open shared object file: No such file or directory".into(),
            _ => crate::log::cause(&error),
        };
        return Err(format!("dlopen() \"{shown}\" failed ({shown}: {why})").into());
    }
    reader.warn(
        source,
        &format!("module \"{shown}\" is not loaded, ignored"),
    );
    Ok(())
}
/// There are no engines, as in any OpenSSL of today that has none installed.
pub fn ssl_engine(_: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = text(&words[0]);
    Err(format!("ENGINE_by_id(\"{name}\") failed (there are no engines)").into())
}
/// A client whose messages go to the log at every level.
pub fn debug_connection(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let word = &words[0][..];
    let rule = |whom| Rule { allows: true, whom };
    if word == b"unix:" {
        reader.main.debugged.push(rule(Whom::Local));
        return Ok(());
    }
    if let Some(((net, bits), is_whole)) = crate::access::parse_network(word) {
        if !is_whole {
            let text = format!("low address bits of {} are meaningless", text(word));
            reader.warn(source, &text);
        }
        reader.main.debugged.push(rule(Whom::Net(net, bits)));
        return Ok(());
    }
    let url = crate::proxy::Url::parse(word).ok();
    let url = url.filter(|url| url.uri.is_none() && url.port.is_none() && !url.is_local());
    let addresses = url.and_then(|url| url.addresses(true));
    let missing = || format!("host not found in debug_connection \"{}\"", text(word));
    for address in addresses.ok_or_else(missing)? {
        if let listen::Address::Net(address) = address {
            let bits = if address.is_ipv4() { 32 } else { 128 };
            reader
                .main
                .debugged
                .push(rule(Whom::Net(address.ip(), bits)));
        }
    }
    Ok(())
}

/// The pool of threads that needs no name.
pub const DEFAULT: &[u8] = b"default";

/// Any other word is passed over, as it is where this directive comes from.
pub fn thread_pool(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let (mut threads, mut most) = (None, 1 << 16);
    for word in &words[1..] {
        let number = |digits| units::number(digits).and_then(|count| usize::try_from(count).ok());
        if let Some(digits) = word.strip_prefix(b"threads=") {
            let wrong = || format!("invalid threads value \"{}\"", text(word));
            threads = Some(
                number(digits)
                    .filter(|count| *count > 0)
                    .ok_or_else(wrong)?,
            );
        } else if let Some(digits) = word.strip_prefix(b"max_queue=") {
            let wrong = || format!("invalid max_queue value \"{}\"", text(word));
            most = number(digits).ok_or_else(wrong)?;
        }
    }
    let name = words[0].clone();
    if reader.main.pools.iter().any(|own| own.name == name) {
        return Err(format!("duplicate thread pool \"{}\"", text(&name)).into());
    }
    let threads = threads.ok_or("\"thread_pool\" must have \"threads\" parameter")?;
    let pool = Pool {
        name,
        threads,
        most,
    };
    reader.main.pools.push(Rc::new(pool));
    Ok(())
}
/// Whether each place names a pool that there is, once the whole file is read.
pub fn check_pools(reader: &mut Reader<'_>) -> Result<(), String> {
    let pools = &mut reader.main.pools;
    if !pools.iter().any(|own| own.name == DEFAULT) {
        let name = DEFAULT.to_vec();
        pools.push(Rc::new(Pool {
            name,
            threads: 32,
            most: 1 << 16,
        }));
    }
    let is_unknown = |(name, _): &&(Vec<u8>, String)| !pools.iter().any(|own| own.name == *name);
    match reader.pools.iter().find(is_unknown) {
        Some((name, place)) => Err(format!("unknown thread pool \"{}\"{place}", text(name))),
        None => Ok(()),
    }
}
