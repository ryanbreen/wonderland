//! CanonicalizeHostname: the whole name of a host of which the user writes the first part.
use crate::{
    config::Settings,
    log::{self, Level},
    reach::family,
};
use bu_krb5::Name;
use bu_ssh::{config::shown, patterns};
use std::net::{IpAddr, SocketAddr};

/// The name of a host, and the addresses that were found for it here. A second look, without the
/// dot at the end, could find another host.
type Whole = (Name, Option<Vec<SocketAddr>>);

/// Look for the whole name. An error says why the host cannot be reached under any.
pub fn find(settings: &Settings, name: &[u8]) -> Result<Whole, String> {
    // Numbers and dots are an address, or are meant to be one.
    let number = name.contains(&b':')
        || bu_inet::inet_aton(name).is_some()
        || !name.iter().any(|b| !matches!(b, b'0'..=b'9' | b'.'));
    let indirect = settings.some("proxycommand").or(settings.some("proxyjump"));
    let always = settings.word("canonicalizehostname") == b"always";
    // A name that only the host in between knows is not one to look up here.
    if number || (indirect.is_some() && !always) {
        return Ok((Name::given(name), None));
    }
    let whole = name.strip_suffix(b".");
    let dots = name.iter().filter(|b| **b == b'.').count();
    let short = whole.is_none() && dots <= settings.number("canonicalizemaxdots") as usize;
    let domains = settings.all("canonicaldomains").iter();
    let domains = domains.filter(|domain| *domain != b"none");
    let tried: Vec<Vec<u8>> = match whole {
        Some(whole) => vec![whole.to_vec()],
        None if short => domains.map(|own| [name, b".", own].concat()).collect(),
        None => Vec::new(),
    };
    for one in tried {
        // The dot at the end keeps the search list of resolv.conf(5) out of it.
        match look(settings, &[&one[..], b"."].concat()) {
            Ok((found, addresses)) => {
                let own = alias(settings, one.clone(), found);
                if own.is_given() {
                    let (name, one) = (shown(name), shown(&one));
                    log::debug(&format!("Canonicalized hostname \"{name}\" => \"{one}\""));
                }
                return Ok((own, Some(addresses)));
            }
            Err(why) => {
                let one = shown(&one);
                log::debug(&format!("ssh: Could not resolve hostname {one}.: {why}"));
            }
        }
    }
    if (short || whole.is_some()) && !settings.yes("canonicalizefallbacklocal") {
        return Err(format!("ssh: Could not resolve host \"{}\"", shown(name)));
    }
    if rules(settings).next().is_none() {
        return Ok((Name::given(name), None));
    }
    let (found, addresses) = look(settings, name).map_err(|why| {
        let name = shown(name);
        format!("ssh: Could not resolve hostname {name}: {why}")
    })?;
    Ok((alias(settings, name.to_vec(), found), Some(addresses)))
}
/// The canonical name that belongs to a name, and its addresses, if there is a host behind that.
fn look(settings: &Settings, name: &[u8]) -> Result<(Vec<u8>, Vec<SocketAddr>), String> {
    let why = |error| bu_inet::lookup_reason(&error).to_string();
    let (mut found, mut addresses) =
        bu_inet::named_endpoints(name, 0, family(settings)).map_err(why)?;
    // Some systems give the name back that was asked for, unless the question is for that alone.
    // The addresses are then those of the same answer: another one can be of another host.
    if found == name && rules(settings).next().is_some() {
        if let Ok((own, all)) = bu_inet::host(name) {
            let mut all = scoped(&addresses, &all);
            all.retain(|one| family(settings).has(one));
            if !all.is_empty() {
                (found, addresses) = (own, all);
            }
        }
    }
    let found = found.strip_suffix(b".").unwrap_or(&found).to_vec();
    Ok((found, addresses))
}
/// These addresses, each with the interface that an answer before has for it, if it needs one.
fn scoped(before: &[SocketAddr], all: &[IpAddr]) -> Vec<SocketAddr> {
    let mut found = Vec::new();
    for ip in all {
        let count = found.len();
        found.extend(before.iter().filter(|one| one.ip() == *ip));
        if found.len() == count {
            found.push(SocketAddr::new(*ip, 0));
        }
    }
    found
}
/// The pairs of CanonicalizePermittedCNAMEs.
fn rules(settings: &Settings) -> impl Iterator<Item = (&[u8], &[u8])> {
    let all = settings.all("canonicalizePermittedcnames").iter();
    all.filter_map(|rule| {
        let at = rule.iter().position(|b| *b == b':')?;
        Some((&rule[..at], &rule[at + 1..]))
    })
}
/// Whether this can be the name of a host. A name server can say anything, not every system looks
/// at that, and %h goes into commands of a shell.
fn is_name(name: &[u8]) -> bool {
    let fine = |b: &u8| b.is_ascii_alphanumeric() || b"-_.".contains(b);
    !name.is_empty() && !name.starts_with(b"-") && name.iter().all(fine)
}
/// The name that this one is an alias of, if the user lets it be one for that. It is from DNS then.
fn alias(settings: &Settings, name: Vec<u8>, found: Vec<u8>) -> Name {
    let mut rules = rules(settings);
    let fits = rules.any(|(from, to)| patterns::host(from, &name) && patterns::host(to, &found));
    if !fits || !is_name(&found) || found.eq_ignore_ascii_case(&name) {
        return Name::given(name);
    }
    let line = format!(
        "Canonicalized DNS aliased hostname \"{}\" => \"{}\"",
        shown(&name),
        shown(&found)
    );
    log::at(Level::Verbose, &line);
    Name::found(found.to_ascii_lowercase())
}

#[test]
fn an_address_keeps_its_interface() {
    let read = |text: &str| -> SocketAddr { text.parse().unwrap() };
    let before = ["[fe80::1%4]:0", "[fe80::1%7]:0", "192.0.2.1:0"].map(read);
    let all = ["192.0.2.1", "fe80::1", "2001:db8::1"].map(|text| text.parse().unwrap());
    let want = [before[2], before[0], before[1], read("[2001:db8::1]:0")];
    assert_eq!(scoped(&before, &all), want);
}
#[test]
fn an_alias_leads_only_to_what_can_be_a_name() {
    let mut settings = Settings::default();
    settings.set("canonicalizePermittedcnames", "*:*");
    for (found, fine) in [
        ("db_1.corp-x.example", true),
        ("$(id).corp.example", false),
        ("a`id`.corp.example", false),
        ("a b.corp.example", false),
        ("-oproxycommand=x.corp.example", false),
        ("", false),
    ] {
        let name = alias(&settings, b"web.corp.example".into(), found.into());
        assert_eq!(name.text() == found.as_bytes(), fine, "{found}");
        assert_eq!(name.is_given(), !fine, "{found}");
    }
}
