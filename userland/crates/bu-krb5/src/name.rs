//! The name of a server, and where it comes from.
use crate::{
    conf::{Canon, Conf},
    realm::{patience, resolve},
    Client,
};
use bu_dns::Resolver;
use std::{io, net::IpAddr, time::Instant};

/// The name of a server for its realm. A ticket says only that a server is the one of this name. So the
/// name also says who chose it, and nothing makes a given name of one that was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Name {
    text: Vec<u8>,
    is_given: bool,
}
impl Name {
    /// One that the user typed, or that a file of settings has.
    pub fn given(text: impl Into<Vec<u8>>) -> Self {
        Self { text: text.into(), is_given: true }
    }
    /// One that the network had a part in: an answer of DNS, or a search domain, which often comes
    /// with the address of this machine.
    pub fn found(text: impl Into<Vec<u8>>) -> Self {
        Self { text: text.into(), is_given: false }
    }
    pub fn is_given(&self) -> bool {
        self.is_given
    }
    pub fn text(&self) -> &[u8] {
        &self.text
    }
    /// The same name in small letters. An address has one form, however it is written.
    pub fn normal(mut self) -> Self {
        self.text.make_ascii_lowercase();
        if let Some(ip) = self.address() {
            self.text = ip.to_string().into();
        }
        self
    }
    /// The address that this is instead of a name.
    pub fn address(&self) -> Option<IpAddr> {
        let short = bu_inet::inet_aton(&self.text).map(IpAddr::from);
        short.or_else(|| bu_inet::parse_ip(&self.text))
    }
    /// The name without what does not count in a realm.
    fn plain(mut self) -> Self {
        self.text = plain(&self.text);
        self
    }
    /// The name in a domain that a file of settings has. A domain without a name adds nothing.
    pub fn within(&self, domain: &[u8]) -> Self {
        let domain = domain.strip_prefix(b".").unwrap_or(domain);
        match plain(domain).is_empty() {
            true => self.clone(),
            false => Self { text: [&self.text, &b"."[..], domain].concat(), is_given: self.is_given },
        }
    }
    /// The name in a domain that the network can have a part in.
    fn found_within(&self, domain: &[u8]) -> Self {
        let whole = self.within(domain);
        match whole.text == self.text {
            true => whole,
            false => Self::found(whole.text),
        }
    }
}
fn plain(name: &[u8]) -> Vec<u8> {
    let end = name.iter().rposition(|b| *b != b'.').map_or(0, |at| at + 1);
    name[..end].to_ascii_lowercase()
}

impl Client {
    /// The whole name of a server, without a question to DNS about what it is called. A short one gets the
    /// domain that krb5.conf(5) has for that, and else the one of resolv.conf(5) that has such a host.
    pub fn whole(&self, name: &Name) -> Name {
        let mut files = Resolver::default();
        files.read(&bu_inet::config("/etc/resolv.conf").unwrap_or_default(), 53);
        whole(&self.conf, name, &files.search, is_there)
    }
    /// Whether krb5.conf(5) lets DNS say what an address is called.
    pub fn names_addresses(&self) -> bool {
        self.conf.canon() != Canon::Never && self.conf.on("rdns", true)
    }
    /// The name that DNS or /etc/hosts has for a host whose own one may be an alias, unless krb5.conf(5)
    /// says dns_canonicalize_hostname = false.
    pub fn alias(&self, name: &Name, until: Instant) -> Option<Vec<u8>> {
        alias(&self.conf, name, |name| resolve(name, name, until).ok().map(|(name, _)| name))
    }
    /// The names that krb5.conf(5) has for a server, in the order to try them: those of DNS too, unless
    /// dns_canonicalize_hostname and rdns say otherwise. Whoever can send false answers of DNS can point
    /// to any server here.
    pub fn canonical(&self, name: &Name, until: Option<Instant>) -> Vec<Name> {
        canonical(&self.conf, name, until.unwrap_or_else(crate::realm::later))
    }
}
fn alias(
    conf: &Conf,
    name: &Name,
    look: impl FnOnce(&str) -> Option<Vec<u8>>,
) -> Option<Vec<u8>> {
    let name = std::str::from_utf8(&name.text).ok().filter(|_| conf.canon() != Canon::Never)?;
    look(name).filter(|name| !name.is_empty() && name.iter().all(u8::is_ascii_graphic))
}
/// Whether there is a host of this whole name.
fn is_there(name: &Name) -> bool {
    // The dot at the end keeps the search domains out of it.
    bu_inet::endpoints(&[name.text(), b"."].concat(), 0).is_ok()
}
fn whole(conf: &Conf, name: &Name, search: &[Vec<u8>], there: impl Fn(&Name) -> bool) -> Name {
    let name = name.clone().plain();
    if name.text.iter().any(|b| b".:".contains(b)) {
        return name;
    }
    if let Some(domain) = conf.text("qualify_shortname") {
        return name.within(domain.as_bytes()).plain();
    }
    let mut all = search.iter().map(|domain| name.found_within(domain).plain());
    let first = all.next().unwrap_or_else(|| name.clone());
    // One domain needs no choice.
    match search.len() > 1 && !there(&first) {
        true => all.find(there).unwrap_or(first),
        false => first,
    }
}
pub(crate) fn canonical(conf: &Conf, name: &Name, until: Instant) -> Vec<Name> {
    let own = whole(conf, name, &Resolver::load(53).search, is_there);
    let look = || {
        let text = |name: &Name| String::from_utf8(name.text.clone());
        let (Ok(name), Ok(own)) = (text(name), text(&own)) else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        resolve(&name, &own, until)
    };
    by_dns(conf, own.clone(), look, |ip| bu_dns::name_of(ip, patience(until)))
}
/// The names with ways to ask for the canonical one and the addresses of the host, and for the name of
/// an address.
fn by_dns(
    conf: &Conf,
    own: Name,
    look: impl FnOnce() -> io::Result<(Vec<u8>, Vec<IpAddr>)>,
    back: impl FnOnce(IpAddr) -> Option<Vec<u8>>,
) -> Vec<Name> {
    let known = || {
        let Ok((name, addresses)) = look() else {
            return own.clone();
        };
        let first = addresses.first().filter(|_| conf.on("rdns", true));
        let name = first.and_then(|ip| back(*ip)).unwrap_or(name);
        // What is no text is no name of a host.
        match std::str::from_utf8(&name).is_ok() {
            true => Name::found(name).plain(),
            false => own.clone(),
        }
    };
    match conf.canon() {
        Canon::Always => vec![known()],
        Canon::Never => vec![own],
        Canon::Fallback => {
            let mut names = vec![own.clone(), known()];
            names.dedup_by(|one, before| one.text == before.text);
            names
        }
    }
}

/// A name server that has another name for the host, and one more for its address.
#[test]
fn a_name_from_dns_is_a_found_one() {
    let own = Name::given("one.a.example");
    let address = Name::found("address.b.example");
    for (more, want) in [
        ("", vec![address.clone()]),
        ("dns_canonicalize_hostname = true\nrdns = true", vec![address.clone()]),
        ("rdns = false", vec![Name::found("alias.b.example")]),
        ("dns_canonicalize_hostname = fallback", vec![own.clone(), address]),
        ("dns_canonicalize_hostname = false", vec![own.clone()]),
    ] {
        let conf = Conf::read(&format!("[libdefaults]\n{more}")).unwrap();
        let look = || Ok((b"alias.b.example".to_vec(), vec![IpAddr::from([192, 0, 2, 1])]));
        let back = |_| Some(b"Address.B.example.".to_vec());
        assert_eq!(by_dns(&conf, own.clone(), look, back), want, "{more}");
    }
}
#[test]
fn an_alias_is_followed_unless_the_file_says_no() {
    let name = Name::given("web.example");
    for (more, answer, want) in [
        ("", "host.example", Some("host.example")),
        ("rdns = false", "host.example", Some("host.example")),
        ("dns_canonicalize_hostname = fallback", "host.example", Some("host.example")),
        ("dns_canonicalize_hostname = false", "host.example", None),
        ("", "", None),
        ("", "a host.example", None),
        ("", "h\u{f6}st.example", None),
    ] {
        let conf = Conf::read(&format!("[libdefaults]\n{more}")).unwrap();
        let look = |name: &str| Some(answer.into()).filter(|_| name == "web.example");
        assert_eq!(alias(&conf, &name, look), want.map(Vec::from), "{more} {answer}");
    }
}
#[test]
fn a_domain_keeps_where_a_name_is_from() {
    let (given, found) = (Name::given, Name::found);
    for (domain, search, name, want) in [
        (None, "", given("One"), given("one")),
        (None, "b.example", given("one"), found("one.b.example")),
        (None, "b.example.", given("one"), found("one.b.example")),
        // Only the second one has the host.
        (None, "b.example c.example", given("one"), found("one.c.example")),
        (None, "b.example d.example", given("one"), found("one.b.example")),
        // A domain without a name adds nothing, and takes nothing away.
        (None, ".", given("one"), given("one")),
        (None, ". c.example", given("one"), found("one.c.example")),
        (Some("."), "b.example", given("one"), given("one")),
        (Some("\"\""), "b.example", given("one"), given("one")),
        (Some("a.example"), "b.example", given("one"), given("one.a.example")),
        (Some("A.example."), "b.example", found("one"), found("one.a.example")),
        // A whole one gets none.
        (Some("a.example"), "b.example", given("One.c.example."), given("one.c.example")),
        (Some("a.example"), "b.example", found("one.c.example"), found("one.c.example")),
        (Some("a.example"), "b.example", given("192.0.2.1"), given("192.0.2.1")),
        (Some("a.example"), "b.example", given("2001:db8::1"), given("2001:db8::1")),
    ] {
        let conf = domain.map(|domain| format!("[libdefaults]\nqualify_shortname = {domain}\n"));
        let conf = Conf::read(&conf.unwrap_or_default()).unwrap();
        let search: Vec<_> = search.split_ascii_whitespace().map(Vec::from).collect();
        let there = |name: &Name| name.text() == b"one.c.example";
        assert_eq!(whole(&conf, &name, &search, there), want, "{domain:?} {search:?} {name:?}");
    }
    assert_eq!(given("0x7f.1").normal(), given("127.0.0.1"));
    assert_eq!(found("2001:DB8:0::1").normal(), found("2001:db8::1"));
}
