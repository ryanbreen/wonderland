//! The directives of ngx_http_proxy_module and ngx_http_upstream_module.
use super::*;
use crate::{
    caching::UPDATING,
    conf::Folder,
    limits::Use,
    outward,
    proxy::{has_variables, ignored, next, Flags, Named, Pass, Swap, To, Url},
    resolver::Resolver,
    tls,
    upstream::{self, Group, Keep, Peer, Way},
};
use std::net::SocketAddr;

/// A group that somebody asked for, or an upstream block.
pub struct Wanted {
    url: Url,
    /// Where proxy_pass or its like names it. An upstream block has none.
    place: Option<String>,
    protocol: Protocol,
    group: Option<Rc<Group>>,
}
/// The upstream block that is being read.
pub struct Draft {
    peers: Vec<Peer>,
    way: Option<Way>,
    most: Option<usize>,
    requests: Option<usize>,
    time: Option<Duration>,
    timeout: Option<Duration>,
    /// Whether the workers share what they know of the servers.
    is_shared: bool,
}

/// Whether a block has a server of this kind already. The last one of several kinds counts.
pub fn is_double(node: &Node, protocol: Protocol) -> bool {
    let own = node.pass.as_ref().map(|pass| pass.protocol);
    own == Some(protocol)
}
/// Ask for the group of an address, which is known once all of the configuration is.
pub fn want(reader: &mut Reader<'_>, source: &Source, url: Url, protocol: Protocol) -> To {
    let (host, port) = url.names();
    reader.groups.push(Wanted {
        url,
        place: Some(source.place()),
        protocol,
        group: None,
    });
    To::Group(reader.groups.len() - 1, host, port)
}
pub fn pass(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let node = &reader.nodes[reader.at];
    if is_double(node, Protocol::Http) {
        return Err(duplicate("proxy_pass").into());
    }
    let location = match &node.kind {
        Kind::Exact(name) | Kind::Prefix(name, _) => Some(name.clone()),
        _ => None,
    };
    let word = &words[0];
    let value = Value::parse(word, &mut reader.names)?;
    let starts = |scheme: &str| {
        let start = word.get(..scheme.len()).unwrap_or_default();
        start.eq_ignore_ascii_case(scheme.as_bytes())
    };
    let is_safe = starts("https://");
    let (to, uri) = if has_variables(&value) {
        (To::Open(value), None)
    } else if is_safe || starts("http://") {
        let url = Url::behind(word, is_safe)?;
        if url.uri.is_some() && location.is_none() {
            return Err(
                "\"proxy_pass\" cannot have URI part in location given by regular \
                        expression, or inside named location, or inside \"if\" statement, or \
                        inside \"limit_except\" block"
                    .into(),
            );
        }
        let uri = url.uri.clone();
        (want(reader, source, url, Protocol::Http), uri)
    } else {
        return Err("invalid URL prefix".into());
    };
    let location = location.unwrap_or_default();
    reader.nodes[reader.at].maker = None;
    reader.nodes[reader.at].pass = Some(Rc::new(Pass {
        to,
        protocol: Protocol::Http,
        is_safe,
        url: word.clone(),
        uri,
        prefix: location.len(),
        location,
        key: None,
    }));
    Ok(())
}

impl Reader<'_> {
    /// Find the servers of each proxy_pass, now that all upstream blocks are read.
    pub fn gather_groups(&mut self) -> Result<Vec<Rc<Group>>, Fault> {
        let mut found: Vec<Rc<Group>> = Vec::new();
        for number in 0..self.groups.len() {
            let own = &self.groups[number];
            let Some(place) = &own.place else {
                found.extend(own.group.clone());
                continue;
            };
            let name = &own.url.host;
            let block = self
                .groups
                .iter()
                .find(|other| other.place.is_none() && other.url.host.eq_ignore_ascii_case(name));
            if let Some(block) = block {
                if let Some(port) = own.url.port {
                    let text = format!("upstream \"{}\" may not have port {port}", text(name));
                    return Err(Fault::Placed(Level::Emerg, text + place));
                }
                found.extend(block.group.clone());
                continue;
            }
            let has_none = self.world == World::Http && own.protocol == Protocol::Http;
            let needs_port = !has_none && !own.url.is_local();
            if needs_port && own.url.port.is_none() {
                let text = format!("no port in upstream \"{}\"", text(name));
                return Err(Fault::Placed(Level::Emerg, text + place));
            }
            if let Some(known) = found.iter().find(|group| group.is(&own.url)) {
                found.push(Rc::clone(known));
                continue;
            }
            let Some(addresses) = own.url.addresses(true) else {
                let text = format!("host not found in upstream \"{}\"", text(name));
                return Err(Fault::Placed(Level::Emerg, text + place));
            };
            let peers = addresses.into_iter().map(Peer::new).collect();
            found.push(Rc::new(Group::of(&own.url, peers)));
        }
        Ok(found)
    }
    fn draft(&mut self) -> &mut Draft {
        self.draft.get_or_insert_with(|| Draft {
            peers: Vec::new(),
            way: None,
            most: None,
            requests: None,
            time: None,
            timeout: None,
            is_shared: false,
        })
    }
}
/// Look at the sizes of the buffers of a block together.
pub fn check_buffers(settings: &Onward, prefix: &str, place: &str) -> Outcome {
    let (count, size) = settings.buffers;
    let largest = settings.buffer_size.max(size);
    let least = format!(
        "must be equal to or greater than the maximum of the value of \
         \"{prefix}_buffer_size\" and one of the \"{prefix}_buffers\"{place}"
    );
    let fail = |text: String| Err(Fault::Placed(Level::Emerg, text));
    if count < 2 {
        return fail(format!(
            "there must be at least 2 \"{prefix}_buffers\"{place}"
        ));
    }
    let busy = settings.busy_buffers_size.unwrap_or(2 * largest);
    if busy < largest {
        return fail(format!("\"{prefix}_busy_buffers_size\" {least}"));
    }
    if busy > size.saturating_mul(count - 1) {
        return fail(format!(
            "\"{prefix}_busy_buffers_size\" must be less than the size of all \"{prefix}_buffers\" \
             minus one buffer{place}"
        ));
    }
    if settings
        .temp_file_write_size
        .is_some_and(|size| size < largest)
    {
        return fail(format!("\"{prefix}_temp_file_write_size\" {least}"));
    }
    let most = settings.max_temp_file_size;
    if most != 0 && most < largest as u64 {
        return fail(format!(
            "\"{prefix}_max_temp_file_size\" must be equal to zero to disable temporary files \
             usage or {least}"
        ));
    }
    Ok(())
}

pub fn upstream(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let name = &words[0];
    let is_it = |own: &Wanted| own.place.is_none() && own.url.host.eq_ignore_ascii_case(name);
    if reader.groups.iter().any(is_it) {
        return Err(format!("duplicate upstream \"{}\"", text(name)).into());
    }
    reader.draft = None;
    let [_, place] = reader.world.places();
    reader.enter(source, reader.at, place)?;
    let Some(draft) = reader.draft.take().filter(|draft| !draft.peers.is_empty()) else {
        return Err("no servers are inside upstream".into());
    };
    if draft.peers.iter().all(|peer| peer.is_backup) {
        return Err(format!("no servers in upstream \"{}\"", text(name)).into());
    }
    let mut group = Group::new(name, None, draft.peers);
    group.way = draft.way.unwrap_or_default();
    if draft.is_shared {
        let failed = |error| format!("mmap() failed ({})", crate::log::cause(&error));
        group.share().map_err(failed)?;
    }
    group.keep = draft.most.map(|most| Keep {
        most,
        requests: draft.requests.unwrap_or(1000),
        time: draft.time.unwrap_or(Duration::from_secs(3600)),
        timeout: draft.timeout.unwrap_or(Duration::from_secs(60)),
    });
    reader.groups.push(Wanted {
        url: Url {
            host: name.clone(),
            port: None,
            uri: None,
            is_safe: false,
        },
        place: None,
        protocol: Protocol::Http,
        group: Some(Rc::new(group)),
    });
    Ok(())
}
pub fn server(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let shown = text(&words[0]);
    let url = match words[0].starts_with(b"unix:") {
        // No URI can stand behind a path here, so that a colon is a part of it.
        true => Url::of_program(&words[0])?,
        false => Url::parse(&words[0])?,
    };
    if url.uri.is_some() {
        return Err(format!("invalid host in upstream \"{shown}\"").into());
    }
    let mut model = Peer::new(crate::listen::Address::Local(Default::default()));
    for word in &words[1..] {
        let wrong = || format!("invalid parameter \"{}\"", text(word));
        let number = |word: &[u8]| units::number(word).and_then(|n| usize::try_from(n).ok());
        let (name, value) = match word.iter().position(|byte| *byte == b'=') {
            Some(end) => (&word[..end], &word[end + 1..]),
            None => (&word[..], &b""[..]),
        };
        match name {
            b"weight" => {
                let weight = number(value).filter(|weight| (1..=1 << 20).contains(weight));
                model.weight = weight.ok_or_else(wrong)? as i64;
            }
            b"max_conns" => model.most = number(value).ok_or_else(wrong)?,
            b"max_fails" => {
                let fails = number(value).and_then(|fails| u32::try_from(fails).ok());
                model.fails = fails.ok_or_else(wrong)?;
            }
            b"fail_timeout" => model.time = units::time(value).ok_or_else(wrong)?,
            b"down" if word == b"down" => model.is_down = true,
            b"backup" if word == b"backup" => {
                if matches!(
                    reader.draft().way,
                    Some(Way::Address | Way::Key(..) | Way::Random(_))
                ) {
                    let text = "balancing method does not support parameter \"backup\"";
                    return Err(text.into());
                }
                model.is_backup = true;
            }
            _ => return Err(wrong().into()),
        }
    }
    let Some(addresses) = url.addresses(true) else {
        let host = text(&url.host);
        return Err(format!("host not found in upstream \"{host}\"").into());
    };
    if reader.world == World::Stream && url.port.is_none() && !url.is_local() {
        return Err(format!("no port in upstream \"{shown}\"").into());
    }
    for address in addresses {
        reader.draft().peers.push(Peer {
            address,
            ..model.clone()
        });
    }
    Ok(())
}
pub fn way(reader: &mut Reader<'_>, source: &Source, way: Way) -> Outcome {
    let is_late = reader.draft().most.is_some();
    if reader.draft().way.replace(way).is_some() || is_late {
        reader.warn(source, "load balancing method redefined");
    }
    Ok(())
}
pub fn resolver(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "resolver";
    if reader.said().resolver.is_some() {
        return Err(duplicate(name).into());
    }
    if reader.world == World::Mail && words == [b"off"] {
        return put(&mut reader.said().resolver, name, None);
    }
    let mut servers: Vec<SocketAddr> = Vec::new();
    let (mut valid, mut has_v4, mut has_v6) = (None, true, true);
    for word in words {
        let wrong = || format!("invalid parameter: {}", text(word));
        let is_on = |word: &[u8]| match word {
            b"on" => Ok(true),
            b"off" => Ok(false),
            _ => Err(wrong()),
        };
        if let Some(time) = word.strip_prefix(b"valid=") {
            valid = Some(units::time(time).ok_or_else(wrong)?);
        } else if let Some(word) = word.strip_prefix(b"ipv4=") {
            has_v4 = is_on(word)?;
        } else if let Some(word) = word.strip_prefix(b"ipv6=") {
            has_v6 = is_on(word)?;
        } else {
            let fail = |what: &str| format!("{what} in resolver \"{}\"", text(word));
            let url = Url::parse(word);
            let mut url = url.map_err(|text| text.replace(" in upstream ", " in resolver "))?;
            if url.uri.is_some() {
                return Err(fail("invalid host").into());
            }
            url.port = url.port.or(Some(53));
            let addresses = url.addresses(true);
            let addresses = addresses.ok_or_else(|| fail("host not found"))?;
            servers.extend(addresses.iter().filter_map(|address| match address {
                crate::listen::Address::Net(address) => Some(*address),
                crate::listen::Address::Local(_) => None,
            }));
        }
    }
    if !has_v4 && !has_v6 {
        return Err("\"ipv4\" and \"ipv6\" cannot both be \"off\"".into());
    }
    if servers.is_empty() {
        return Err("no name servers defined".into());
    }
    let resolver = Resolver::new(servers, valid, has_v4, has_v6);
    put(&mut reader.said().resolver, name, Some(Rc::new(resolver)))
}
pub fn random(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let wrong = |word| Err(format!("invalid parameter \"{}\"", text(word)).into());
    let has_two = match words {
        [] => false,
        [two] | [two, _] if two != b"two" => return wrong(two),
        [_, how] if how != b"least_conn" => return wrong(how),
        _ => true,
    };
    way(reader, source, Way::Random(has_two))
}
/// The memory that the workers share for a group. Its size is only looked at: the servers here
/// get as much as they need.
pub fn zone(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = &words[0];
    if name.is_empty() {
        return Err("invalid zone name \"\"".into());
    }
    let size = match words.get(1) {
        None => None,
        Some(word) => {
            let wrong = || format!("invalid zone size \"{}\"", text(word));
            let size = units::size(word).ok_or_else(wrong)?;
            if size < 8 * 4096 {
                return Err(format!("zone \"{}\" is too small", text(name)).into());
            }
            Some(size as usize)
        }
    };
    super::zone(reader, name, size, Use::Servers)?;
    reader.draft().is_shared = true;
    Ok(())
}
pub fn hash(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let key = Value::parse(&words[0], &mut reader.names)?;
    let is_consistent = match words.get(1) {
        None => false,
        Some(word) if word == b"consistent" => true,
        Some(word) => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
    };
    way(reader, source, Way::Key(key, is_consistent))
}
pub fn keepalive(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    if reader.draft().most.is_some() {
        return Err(duplicate("keepalive").into());
    }
    let most = units::number(&words[0]).filter(|most| *most > 0);
    let wrong = || {
        format!(
            "invalid value \"{}\" in \"keepalive\" directive",
            text(&words[0])
        )
    };
    reader.draft().most = Some(most.ok_or_else(wrong)? as usize);
    Ok(())
}
pub fn keepalive_requests(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "keepalive_requests";
    let count = number(name, &words[0])?;
    put(&mut reader.draft().requests, name, count)
}
pub fn keepalive_time(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "keepalive_time";
    let time = units::time(&words[0]).ok_or(invalid(name))?;
    put(&mut reader.draft().time, name, time)
}
pub fn keepalive_timeout(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "keepalive_timeout";
    let time = units::time(&words[0]).ok_or(invalid(name))?;
    put(&mut reader.draft().timeout, name, time)
}
pub fn number(name: &str, word: &[u8]) -> Result<usize, String> {
    let number = units::number(word).and_then(|number| usize::try_from(number).ok());
    number.ok_or_else(|| format!("\"{name}\" directive invalid number"))
}

/// One more of a list that a block has.
pub fn push<T>(slot: &mut Option<Rc<Vec<T>>>, item: T) -> Outcome {
    let list = slot.get_or_insert_default();
    match Rc::get_mut(list) {
        Some(list) => list.push(item),
        None => return Err("a list that is in use already".into()),
    }
    Ok(())
}
pub fn set_header(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let value = Value::parse(&words[1], &mut reader.names)?;
    let name = &words[0];
    if !name.is_empty() && !bu_http::token(name) {
        return Err(format!("invalid name of a field \"{}\"", text(name)).into());
    }
    push(&mut of.said(reader).set_header, (name.clone(), value))
}
/// A file with a certificate or a key, whose name can have variables. A key can be a file in the
/// words of a store too.
pub fn secret(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
) -> Result<Option<outward::Named>, Fault> {
    let mut word = &words[0][..];
    if let Some(path) = word.strip_prefix(b"store:file:") {
        if name.ends_with("_key") {
            // In front of a whole path there can be the host, which is none.
            word = path
                .strip_prefix(b"//")
                .filter(|path| path.starts_with(b"/"))
                .unwrap_or(path);
        }
    }
    if let Some(kind) = [&b"engine:"[..], b"store:"]
        .iter()
        .find(|kind| word.starts_with(kind))
    {
        let kind = text(kind);
        return Err(format!("\"{kind}\" in \"{name}\" is not supported").into());
    }
    let value = match tls::is_data(word) {
        true => Value::parse(word, &mut reader.names)?,
        false => reader.path_value(word, true)?,
    };
    let named = outward::Named {
        word: word.to_vec(),
        value,
        folder: Rc::new(match word.starts_with(b"$") {
            true => reader.path(b"", true),
            false => Vec::new(),
        }),
    };
    Ok(Some(named).filter(|_| !word.is_empty()))
}

/// A rule of two words, the first of which can be a pattern.
fn swap(reader: &mut Reader<'_>, words: Words<'_>, icase: bool) -> Result<Swap, Fault> {
    let to = Value::parse(&words[1], &mut reader.names)?;
    Ok(match pattern(reader, &words[0], icase)? {
        Some(pattern) => Swap::Like(pattern, to),
        None => Swap::Text(Value::parse(&words[0], &mut reader.names)?, to),
    })
}
fn pattern(
    reader: &mut Reader<'_>,
    word: &[u8],
    icase: bool,
) -> Result<Option<Rc<Pattern>>, Fault> {
    let Some(rest) = word.strip_prefix(b"~") else {
        return Ok(None);
    };
    let (rest, icase) = match rest.strip_prefix(b"*") {
        Some(rest) => (rest, true),
        None => (rest, icase),
    };
    Ok(Some(Pattern::new(rest, icase, &mut reader.names)?))
}
/// Put a rule behind the others, unless the list is "off", or is to be that behind some rules.
fn add_rule<T>(slot: &mut Option<Rc<Vec<T>>>, name: &str, rule: Option<T>) -> Outcome {
    match (slot.as_ref(), rule) {
        (None, None) => *slot = Some(Rc::default()),
        (Some(list), Some(rule)) if !list.is_empty() => return push(slot, rule),
        (None, Some(rule)) => return push(slot, rule),
        _ => return Err(duplicate(name).into()),
    }
    Ok(())
}
pub fn redirect(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "proxy_redirect";
    let rule = match words {
        [word] if word == b"off" => None,
        [word] if word == b"default" => {
            let pass = reader.nodes[reader.at].pass.as_ref();
            match pass.map(|pass| &pass.to) {
                Some(To::Group(..)) => Some(Swap::Default),
                Some(To::Open(_)) => {
                    return Err(
                        "\"proxy_redirect default\" cannot be used with \"proxy_pass\" \
                                directive with variables"
                            .into(),
                    )
                }
                None => {
                    return Err("\"proxy_redirect default\" should be placed after the \
                                \"proxy_pass\" directive"
                        .into())
                }
            }
        }
        [word] => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
        words => Some(swap(reader, words, false)?),
    };
    add_rule(&mut reader.said().proxy_redirect, name, rule)
}
/// proxy_cookie_domain and proxy_cookie_path.
pub fn cookie(
    reader: &mut Reader<'_>,
    name: &str,
    words: Words<'_>,
    slot: Slot<Rc<Vec<Swap>>>,
) -> Outcome {
    let rule = match words {
        [word] if word == b"off" => None,
        [word] => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
        // The case of a domain says nothing.
        words => Some(swap(reader, words, name == "proxy_cookie_domain")?),
    };
    add_rule(slot(reader.said()), name, rule)
}
pub fn cookie_flags(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let rule = match words {
        [word] if word == b"off" => None,
        [word] => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
        [word, flags @ ..] => {
            let cookie = match pattern(reader, word, false)? {
                Some(pattern) => Named::Like(pattern),
                None => Named::Text(Value::parse(word, &mut reader.names)?),
            };
            let flags = flags
                .iter()
                .map(|flag| Value::parse(flag, &mut reader.names));
            Some(Flags {
                cookie,
                flags: flags.collect::<Result<_, _>>()?,
            })
        }
        [] => None,
    };
    add_rule(
        &mut reader.said().proxy_cookie_flags,
        "proxy_cookie_flags",
        rule,
    )
}

/// The bits of some words, with a warning for one that comes again.
pub(super) fn bits(
    reader: &Reader<'_>,
    source: &Source,
    words: Words<'_>,
    known: &[(String, u16)],
) -> Result<u16, Fault> {
    let mut set = 0;
    for word in words {
        let shown = text(word);
        let found = known
            .iter()
            .find(|(name, _)| shown.eq_ignore_ascii_case(name));
        let Some((_, bit)) = found else {
            return Err(format!("invalid value \"{shown}\"").into());
        };
        if set & bit != 0 {
            reader.warn(source, &format!("duplicate value \"{shown}\""));
        }
        set |= bit;
    }
    Ok(set)
}
/// The bit of "off", which counts for more than all others.
const OFF: u16 = 1 << 15;
/// The words of proxy_next_upstream and of proxy_cache_use_stale. Each takes all of them, as in
/// the original, although "non_idempotent" says nothing to the second and "updating" nothing to
/// the first. An application is no gateway, so nobody asks for the codes of one, and gRPC has no
/// cache. memcached has words of its own.
pub(super) fn kinds(protocol: Protocol) -> Vec<(String, u16)> {
    if protocol == Protocol::Memcached {
        let known = [
            ("error", next::ERROR),
            ("timeout", next::TIMEOUT),
            ("invalid_response", next::INVALID),
            ("not_found", next::NOT_FOUND),
            ("off", OFF),
        ];
        return known.map(|(name, bit)| (name.into(), bit)).into();
    }
    let is_gateway = matches!(protocol, Protocol::Http | Protocol::Grpc);
    let is_known = |code: u16| is_gateway || !matches!(code, 502 | 504);
    let codes = next::CODES.iter().filter(|(code, _)| is_known(*code));
    let mut known: Vec<(String, u16)> = codes
        .map(|(code, bit)| (format!("http_{code}"), *bit))
        .collect();
    for (name, bit) in [
        ("error", next::ERROR),
        ("timeout", next::TIMEOUT),
        ("invalid_header", next::INVALID),
        ("non_idempotent", next::NOT_IDEMPOTENT),
        ("updating", UPDATING),
        ("off", OFF),
    ] {
        known.push((name.into(), bit));
    }
    known.retain(|(_, bit)| *bit != UPDATING || protocol != Protocol::Grpc);
    known
}
pub fn next_upstream(
    reader: &mut Reader<'_>,
    source: &Source,
    words: Words<'_>,
    of: &Of<'_>,
) -> Outcome {
    let set = bits(reader, source, words, &kinds(of.protocol))?;
    add(&mut of.said(reader).next_upstream, set);
    Ok(())
}
/// Another line adds to the first one, and "off" wins.
pub(super) fn add(slot: &mut Option<u16>, set: u16) {
    *slot = Some(match *slot {
        _ if set & OFF != 0 => 0,
        Some(0) => 0,
        old => old.unwrap_or(0) | set,
    });
}
pub fn ignore_headers(
    reader: &mut Reader<'_>,
    source: &Source,
    words: Words<'_>,
    of: &Of<'_>,
) -> Outcome {
    let known: Vec<(String, u16)> = vec![
        ("X-Accel-Redirect".into(), ignored::REDIRECT),
        ("X-Accel-Limit-Rate".into(), ignored::LIMIT_RATE),
        ("X-Accel-Buffering".into(), ignored::BUFFERING),
        ("X-Accel-Charset".into(), ignored::CHARSET),
        ("X-Accel-Expires".into(), ignored::ACCEL_EXPIRES),
        ("Expires".into(), ignored::EXPIRES),
        ("Cache-Control".into(), ignored::CACHE_CONTROL),
        ("Set-Cookie".into(), ignored::SET_COOKIE),
        ("Vary".into(), ignored::VARY),
    ];
    let set = bits(reader, source, words, &known)?;
    *of.said(reader).ignore_headers.get_or_insert(0) |= set;
    Ok(())
}

/// proxy_temp_path and client_body_temp_path. The levels of folders below it are for names of
/// files, and the files here have none.
pub fn folder(reader: &Reader<'_>, name: &str, words: Words<'_>) -> Result<Folder, Fault> {
    let mut levels = words[1..].iter().map(|word| units::number(word));
    let sum = levels.try_fold(0, |sum: u64, level| {
        level.filter(|level| *level > 0)?.checked_add(sum)
    });
    if sum.is_none_or(|sum| sum > 10) {
        return Err(invalid(name).into());
    }
    let path = reader.path(&words[0], false);
    Ok(Folder(Rc::new(path), true))
}

/// The address of proxy_bind, with a port or without.
pub fn local_address(word: &[u8]) -> Result<SocketAddr, String> {
    let shown = text(word);
    let address = shown.parse::<SocketAddr>().ok().or_else(|| {
        let plain = shown.trim_start_matches('[').trim_end_matches(']');
        plain
            .parse::<IpAddr>()
            .ok()
            .map(|address| (address, 0).into())
    });
    address.ok_or_else(|| format!("invalid address \"{shown}\""))
}
pub fn bind(reader: &mut Reader<'_>, _: &Source, words: Words<'_>, of: &Of<'_>) -> Outcome {
    let value = match words {
        [word] if word == b"off" => Value::default(),
        words => Value::parse(&words[0], &mut reader.names)?,
    };
    if let Some(word) = value.plain().filter(|word| !word.is_empty()) {
        local_address(word)?;
    }
    let is_transparent = match words.get(1) {
        Some(word) if word == b"transparent" => {
            if !upstream::has_transparent() {
                return Err("this system has no \"transparent\" connections".into());
            }
            reader.main.is_transparent = true;
            true
        }
        Some(word) => return Err(format!("invalid parameter \"{}\"", text(word)).into()),
        None => false,
    };
    let own = Some((value, is_transparent));
    put(&mut of.said(reader).bind, of.name, own)
}
