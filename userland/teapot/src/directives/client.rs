//! The directives of ngx_http_realip_module, ngx_http_referer_module, ngx_http_browser_module, and
//! ngx_http_geo_module.
use super::*;
use crate::{
    access::{self, Net},
    browser::{self, Browser},
    geo::{Added, Geo, Networks, Ranges, Table},
    proxy::Url,
    referer::Referers,
};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// A network of a directive, with a warning for bits that say nothing.
fn network(reader: &Reader<'_>, source: &Source, word: &[u8]) -> Option<Net> {
    let (net, is_whole) = access::parse_network(word)?;
    if !is_whole {
        let text = format!("low address bits of {} are meaningless", text(word));
        reader.warn(source, &text);
    }
    Some(net)
}
fn trust((net, bits): Net) -> Rule {
    Rule {
        allows: true,
        whom: Whom::Net(net, bits),
    }
}

pub fn set_real_ip_from(reader: &mut Reader<'_>, source: &Source, words: Words<'_>) -> Outcome {
    let word = &words[0];
    let mut rules = Vec::new();
    if word == b"unix:" {
        rules.push(Rule {
            allows: true,
            whom: Whom::Local,
        });
    } else if let Some(net) = network(reader, source, word) {
        rules.push(trust(net));
    } else {
        let url = Url::parse(word).ok();
        let url = url.filter(|url| url.uri.is_none() && url.port.is_none());
        let addresses = url.and_then(|url| url.addresses(true));
        let wrong = || format!("host not found in set_real_ip_from \"{}\"", text(word));
        for address in addresses.ok_or_else(wrong)? {
            if let crate::listen::Address::Net(address) = address {
                let bits = if address.is_ipv4() { 32 } else { 128 };
                rules.push(trust((address.ip(), bits)));
            }
        }
    }
    let slot = &mut reader.said().set_real_ip_from;
    for rule in rules {
        proxy::push(slot, rule)?;
    }
    Ok(())
}
pub fn real_ip_header(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let name = "real_ip_header";
    let header = match words[0].to_ascii_lowercase() {
        word if word == b"proxy_protocol" => RealHeader::Proxied,
        word if word == b"x-forwarded-for" => RealHeader::Forwarded,
        word => RealHeader::Named(word),
    };
    put(&mut reader.said().real_ip_header, name, Rc::new(header))
}

pub fn modern_browser(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let slot = reader.said().modern_browser.get_or_insert_default();
    let modern = Rc::get_mut(slot).ok_or("a list that is in use already")?;
    let word = &words[0];
    let known = [
        ("opera", Browser::Opera),
        ("msie", Browser::Msie),
        ("gecko", Browser::Gecko),
        ("safari", Browser::Safari),
        ("konqueror", Browser::Konqueror),
    ];
    match words.get(1) {
        None if word == b"unlisted" => modern.has_unlisted = true,
        None => return Err(format!("no version for the browser \"{}\"", text(word)).into()),
        Some(version) => {
            let mut known = known.iter();
            let browser = known.find(|own| word.eq_ignore_ascii_case(own.0.as_bytes()));
            let wrong = || format!("unknown browser name \"{}\"", text(word));
            let browser = browser.ok_or_else(wrong)?.1;
            let wrong = || format!("invalid browser version \"{}\"", text(version));
            modern.add(browser, browser::least(version).ok_or_else(wrong)?);
        }
    }
    Ok(())
}
pub fn valid_referers(reader: &mut Reader<'_>, _: &Source, words: Words<'_>) -> Outcome {
    let slot = &mut reader.said().valid_referers;
    let mut own = slot.take().flatten().unwrap_or_default();
    for word in words {
        // Patterns are compared without regard to case, like the names of hosts.
        let pattern = match word.strip_prefix(b"~") {
            Some(pattern) => Some(Pattern::new(pattern, true, &mut reader.names)?),
            None => None,
        };
        let valid = Rc::get_mut(&mut own).ok_or("a list that is in use already")?;
        match (&word[..], pattern) {
            (b"none", _) => valid.allows_none = true,
            (b"blocked", _) => valid.allows_blocked = true,
            (b"server_names", _) => valid.has_server = true,
            (b"", _) => return Err("invalid referer \"\"".into()),
            (_, Some(pattern)) => {
                valid.names.add_pattern(pattern, Vec::new());
                valid.has_names = true;
            }
            (word, None) => {
                let slash = word.iter().position(|byte| *byte == b'/');
                let (host, path) = word.split_at(slash.unwrap_or(word.len()));
                let name = host.to_ascii_lowercase();
                if !names::is_valid(&name) || name.windows(2).any(|pair| pair == b"..") {
                    let text = format!("invalid hostname or wildcard \"{}\"", text(host));
                    return Err(text.into());
                }
                if !valid.names.add(&name, path.into()) {
                    return Err(format!("conflicting parameter \"{}\"", text(host)).into());
                }
                valid.has_names = true;
            }
        }
    }
    reader.said().valid_referers = Some(Some(own));
    Ok(())
}
impl Reader<'_> {
    /// Whether each list of referers has one that a page can have.
    pub fn check_referers(&self) -> Outcome {
        let lacks = |own: &Rc<Referers>| {
            (own.allows_none || own.allows_blocked) && !own.has_names && !own.has_server
        };
        let mut lists = self.nodes.iter();
        match lists.any(|node| node.settings.valid_referers.as_ref().is_some_and(lacks)) {
            true => Err(Fault::Placed(
                Level::Emerg,
                "the \"none\" or \"blocked\" referers are specified in the \"valid_referers\" \
                 directive without any valid referer"
                    .into(),
            )),
            false => Ok(()),
        }
    }
}

const EVERY: [Net; 2] = [
    (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
    (IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0),
];
/// Two addresses of IPv4 with a dash between them.
fn range(word: &[u8]) -> Option<(u32, u32)> {
    let (start, end) = std::str::from_utf8(word).ok()?.split_once('-')?;
    let number = |text: &str| text.parse::<Ipv4Addr>().ok().map(u32::from);
    let (start, end) = (number(start)?, number(end)?);
    (start <= end).then_some((start, end))
}
pub fn geo(reader: &mut Reader<'_>, source: &mut Source, words: Words<'_>) -> Outcome {
    let of = match words {
        [_] => None,
        [of, ..] => {
            variable_name(of)?;
            Some(Value::parse(of, &mut reader.names)?)
        }
        [] => None,
    };
    let name = variable_name(&words[words.len() - 1])?.to_vec();
    let mut geo = Geo {
        of,
        table: Table::Networks(Networks::default()),
        proxies: Vec::new(),
        is_recursive: false,
    };
    let mut is_empty = true;
    reader.read(source, true, &mut |reader, source, words, end| {
        if end == End::Open {
            return Err("unexpected \"{\"".into());
        }
        let (key, value) = match words {
            [word] if word == b"ranges" => {
                if !is_empty {
                    let text = "the \"ranges\" directive must be the first directive inside \
                                \"geo\" block";
                    return Err(text.into());
                }
                geo.table = Table::Ranges(Ranges::default());
                return Ok(());
            }
            [word] if word == b"proxy_recursive" => {
                geo.is_recursive = true;
                return Ok(());
            }
            [key, value] => (&key[..], value),
            _ => return Err("invalid number of the geo parameters".into()),
        };
        let again = |what: &str, old: Option<Vec<u8>>| {
            if let Some(old) = old {
                let (key, value, old) = (text(key), text(value), text(&old));
                let text =
                    format!("duplicate {what} \"{key}\", value: \"{value}\", old value: \"{old}\"");
                reader.warn(source, &text);
            }
        };
        if key == b"proxy" {
            let net = network(reader, source, value);
            let net = net.ok_or_else(|| format!("invalid network \"{}\"", text(value)))?;
            geo.proxies.push(trust(net));
            return Ok(());
        }
        is_empty = false;
        let (word, is_gone) = match key {
            b"delete" => (&value[..], true),
            key => (key, false),
        };
        let missing = |what: &str| {
            let text = format!("no {what} \"{}\" to delete", text(word));
            reader.warn(source, &text);
        };
        match &mut geo.table {
            Table::Networks(networks) => {
                if key == b"default" {
                    let old = EVERY.map(|net| networks.put(net, value.clone()));
                    again("network", old.into_iter().flatten().next());
                    return Ok(());
                }
                let net = network(reader, source, word);
                let net = net.ok_or_else(|| format!("invalid network \"{}\"", text(word)))?;
                match is_gone {
                    true if networks.remove(net) => (),
                    true => missing("network"),
                    false => again("network", networks.put(net, value.clone())),
                }
            }
            Table::Ranges(ranges) => {
                if key == b"default" {
                    again("network", ranges.default.replace(value.clone()));
                    return Ok(());
                }
                let own = range(word).ok_or_else(|| format!("invalid range \"{}\"", text(word)))?;
                if is_gone {
                    if !ranges.remove(own.0, own.1) {
                        missing("address range");
                    }
                    return Ok(());
                }
                match ranges.put(own.0, own.1, value.clone()) {
                    Added::New => (),
                    Added::Again(old) => again("range", Some(old)),
                    Added::Overlaps(start, end) => {
                        let [start, end] = [start, end].map(Ipv4Addr::from);
                        let word = text(word);
                        let text = format!("range \"{word}\" overlaps \"{start}-{end}\"");
                        return Err(text.into());
                    }
                }
            }
        }
        Ok(())
    })?;
    let number = reader.maps.len();
    reader.names.define(&name, value::Source::Map(number))?;
    reader.maps.push(Lookup::Geo(geo));
    Ok(())
}
