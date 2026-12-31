//! Key servers that speak LDAP (RFC 4511). The entry `cn=pgpServerInfo` below a naming context says
//! where the keys are. Each key is an entry of the class pgpKeyInfo there, with the armored key in
//! pgpKey, and what one can search for in other attributes. A server whose entry names GnuPG and a
//! version of 2 or more knows fingerprints and addresses as well.
use bu_ldap::{
    add, bind, filter, replace, search, start_tls, Attribute, Attributes, Client, End, ADDED,
    BELOW, BOUND, EXTENDED_REPLY, MODIFIED, THIS,
};
use bu_pgp::{
    algorithm::{DSA, ELGAMAL, RSA},
    keyblock::{Keyblock, State},
    ring::Who,
    say::{hex, seconds, shown, stamp, unhex, Failure, Result},
    signature::mailbox,
};
use bu_secret::Secret;
use std::io::{Read, Write};

/// The front of the codes for what a server did, and of the ones for what it said.
const NET: u32 = 10 << 24;
const SAID: u32 = 768;
/// How many places are asked for the entry about the keys.
const CONTEXTS: usize = 16;
const NO_ENTRY: u32 = 32;
const SIZE_LIMIT: u32 = 4;

/// When the connection turns to TLS.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tls {
    Never,
    Asked,
    AtOnce,
}
/// A server, as its name says, and who asks it.
pub struct Place {
    pub host: Vec<u8>,
    pub port: u16,
    pub tls: Tls,
    login: Option<(Vec<u8>, Secret)>,
    /// Where the entry about the keys is looked for first.
    base: Option<Vec<u8>>,
}
fn bad_name() -> Failure {
    Failure::new("Syntax error in URI", NET + 46)
}
fn unsupported() -> Failure {
    Failure::new("Not supported", NET + 60)
}
fn port(text: &str, usual: u16) -> Result<u16> {
    match text {
        "" => Ok(usual),
        _ => text
            .parse()
            .ok()
            .filter(|own| *own != 0)
            .ok_or_else(bad_name),
    }
}
/// A host that may stand in brackets, and what follows it.
fn host(text: &str) -> Result<(&str, &str)> {
    match text.strip_prefix('[') {
        Some(own) => own.split_once(']').ok_or_else(bad_name),
        None => Ok(text.split_at(text.find(':').unwrap_or(text.len()))),
    }
}
impl Place {
    /// Whether this is the name of such a server.
    pub fn is_named(name: &str) -> bool {
        let front = name.split(':').next().unwrap_or_default();
        name.contains(':') && matches!(&front.to_ascii_lowercase()[..], "ldap" | "ldaps" | "ldapi")
    }
    /// `ldap[s]://host[:port][/base][????bindname=user,password=word]`, where ldaps means that the
    /// connection turns to TLS on the usual port, or `ldap:host:port:user:password:base:flags`.
    pub fn read(name: &str) -> Result<Self> {
        let (scheme, rest) = name.split_once(':').ok_or_else(bad_name)?;
        let secure = match &scheme.to_ascii_lowercase()[..] {
            "ldap" => false,
            "ldaps" => true,
            _ => return Err(unsupported()),
        };
        let mut own = Self {
            host: Vec::new(),
            port: 389,
            tls: if secure { Tls::Asked } else { Tls::Never },
            login: None,
            base: None,
        };
        let (mut user, mut word) = (Vec::new(), Vec::new());
        match rest.strip_prefix("//") {
            Some(rest) => {
                let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
                let (place, rest) = rest.split_at(end);
                let (name, number) = host(place)?;
                own.host = name.into();
                own.port = port(number.trim_start_matches(':'), 389)?;
                let mut parts = rest.strip_prefix('/').unwrap_or(rest).split('?');
                let base = bu_http::url::decode(parts.next().unwrap_or_default().as_bytes());
                own.base = Some(base).filter(|own| !own.is_empty());
                for more in parts.nth(3).unwrap_or_default().split(',') {
                    let (name, value) = more.split_once('=').unwrap_or((more, ""));
                    let value = || bu_http::url::decode(value.as_bytes());
                    match &name.to_ascii_lowercase()[..] {
                        "bindname" => user = value(),
                        "password" => word = value(),
                        _ => {}
                    }
                }
            }
            None => {
                let (name, rest) = host(rest)?;
                own.host = name.into();
                let mut words = rest.strip_prefix(':').unwrap_or(rest).split(':');
                let mut next = || words.next().unwrap_or_default();
                let number = next();
                (user, word) = (next().into(), next().into());
                let base = next().as_bytes().to_vec();
                for flag in next().split(',').map(str::trim) {
                    own.tls = match flag {
                        "" => continue,
                        "plain" => Tls::Never,
                        "starttls" => Tls::Asked,
                        "ldaptls" => Tls::AtOnce,
                        // For those that this system does not have.
                        "ntds" | "areconly" => continue,
                        // Whoever errs here may believe that nobody else can read along.
                        _ => {
                            let text = "unknown flag in the name of the LDAP server";
                            return Err(Failure::new(text, NET + 46));
                        }
                    };
                }
                own.port = port(number, if own.tls == Tls::AtOnce { 636 } else { 389 })?;
                own.base = Some(base).filter(|own| !own.is_empty());
            }
        }
        if own.host.is_empty() {
            return Err(Failure::new("Unknown host", NET + 49));
        }
        let word = Secret(word);
        own.login = (!user.is_empty()).then_some((user, word));
        Ok(own)
    }
    /// The server without what only it and its user should know.
    pub fn told(&self) -> String {
        let scheme = if self.tls == Tls::Never {
            "ldap"
        } else {
            "ldaps"
        };
        let host = shown(&self.host);
        match self.host.contains(&b':') {
            true => format!("{scheme}://[{host}]"),
            false => format!("{scheme}://{host}"),
        }
    }
}

/// What the server says of a request that it did not do.
fn refused(end: &End) -> Failure {
    let why = match end.code {
        1 => "operations error",
        2 => "protocol error",
        3 => "time limit exceeded",
        SIZE_LIMIT => "size limit exceeded",
        7 => "authentication method not supported",
        8 => "stronger authentication required",
        10 => "referral",
        11 => "administrative limit exceeded",
        13 => "confidentiality required",
        17 => "undefined attribute type",
        19 => "constraint violation",
        20 => "attribute or value exists",
        21 => "invalid attribute syntax",
        NO_ENTRY => "no such object",
        34 => "invalid distinguished name",
        48 => "inappropriate authentication",
        49 => "invalid credentials",
        50 => "insufficient access rights",
        51 => "busy",
        52 => "unavailable",
        53 => "unwilling to perform",
        65 => "object class violation",
        68 => "entry already exists",
        _ => "error",
    };
    let mut text = format!("the LDAP server says: {why}");
    if !end.text.is_empty() {
        let own = &end.text[..end.text.len().min(200)];
        text.push_str(&format!(" ({})", shown(own)));
    }
    Failure::new(text, SAID + end.code.min(255))
}
fn good(end: End) -> Result<()> {
    match end.code {
        0 => Ok(()),
        _ => Err(refused(&end)),
    }
}

/// A name without its first part, so that the entry above it.
fn above(name: &[u8]) -> Option<&[u8]> {
    let mut at = 0;
    while let Some(b) = name.get(at) {
        match b {
            b'\\' => at += 1,
            b',' => return Some(name[at + 1..].trim_ascii_start()),
            _ => {}
        }
        at += 1;
    }
    None
}

/// The keys of a server.
struct Space {
    base: Vec<u8>,
    /// The server knows fingerprints and addresses.
    knows: bool,
    /// Entries have the fingerprint for their name.
    by_print: bool,
}
/// A session, once the connection is as safe as it was to be.
pub struct Session<S> {
    client: Client<S>,
    space: Space,
    /// How many seconds a search may take, or 0.
    seconds: u32,
}
/// Ask for TLS, and give the connection back for it.
pub fn upgraded<S: Read + Write>(stream: S) -> Result<S> {
    let mut client = Client::new(stream, 1 << 16);
    good(client.done(&start_tls(), EXTENDED_REPLY)?)?;
    Ok(client.into_stream())
}
impl<S: Read + Write> Session<S> {
    pub fn new(stream: S, place: &Place, seconds: u32, most: usize) -> Result<Self> {
        let mut client = Client::new(stream, most);
        if let Some((user, word)) = &place.login {
            good(client.done(&bind(user, 0x80, word), BOUND)?)?;
        }
        let any = filter::present("objectClass");
        let mut look = |name: &[u8], what: &[&str]| -> Result<Attributes> {
            let (all, end) = client.find(&search(name, THIS, seconds, &any, what))?;
            match end.code {
                0 | NO_ENTRY => Ok(all.into_iter().next().unwrap_or_default()),
                _ => Err(refused(&end)),
            }
        };
        let mut contexts: Vec<Vec<u8>> = match &place.base {
            Some(own) => [Some(&own[..]), above(own)]
                .into_iter()
                .flatten()
                .map(<[u8]>::to_vec)
                .collect(),
            None => {
                let what = "namingContexts";
                look(b"", &[what])?.of(what).to_vec()
            }
        };
        contexts.truncate(CONTEXTS);
        let names = ["pgpBaseKeySpaceDN", "pgpVersion", "pgpSoftware"];
        let mut space = None;
        for own in contexts {
            let own = look(&[b"cn=pgpServerInfo,", &own[..]].concat(), &names)?;
            let Some(base) = own.first(names[0]).filter(|own| !own.is_empty()) else {
                continue;
            };
            let version = String::from_utf8_lossy(own.first(names[1]).unwrap_or_default());
            let end = version.find(|own: char| !own.is_ascii_digit());
            let number = version[..end.unwrap_or(version.len())].parse().unwrap_or(0);
            let software = own.first(names[2]).unwrap_or_default();
            let knows = number >= 2 && software.eq_ignore_ascii_case(b"GnuPG");
            space = Some(Space {
                base: base.to_vec(),
                knows,
                by_print: knows && version.contains("ntds"),
            });
            break;
        }
        let space = space.ok_or_else(|| {
            let text = "the LDAP server does not say where it has keys";
            Failure::new(text, NET + 1)
        })?;
        Ok(Self {
            client,
            space,
            seconds,
        })
    }
    pub fn leave(self) {
        self.client.leave();
    }

    /// The filter for the keys that somebody means.
    fn filter(&self, who: &Who) -> Result<Vec<u8>> {
        const NAME: &str = "pgpUserID";
        let knows = self.space.knows;
        // Nobody wants to have a key for an address that is not good any more.
        let usable = |own: Vec<u8>| {
            let bad = ["pgpRevoked", "pgpDisabled"].map(|own| filter::equal(own, b"1"));
            let bad = filter::any(&[&bad[0], &bad[1]]);
            filter::all(&[&own, &filter::not(&bad)])
        };
        Ok(match who {
            Who::Id(own) | Who::Exactly(own) => {
                let text = hex(own);
                let text = text.as_bytes();
                match own.len() {
                    4 => filter::equal("pgpKeyID", text),
                    20 | 32 if knows => filter::any(&[
                        &filter::equal("gpgFingerprint", text),
                        &filter::equal("gpgSubFingerprint", text),
                    ]),
                    // The number is the start of the fingerprint of a newer key.
                    32 => filter::equal("pgpCertID", &text[..16]),
                    _ => filter::equal("pgpCertID", &text[text.len() - 16..]),
                }
            }
            Who::Name(own) => filter::equal(NAME, own),
            Who::Part(own) => filter::holds(NAME, own),
            Who::Mail(own) if knows => usable(filter::equal("gpgMailbox", own)),
            Who::PartOfMail(own) if knows => usable(filter::holds("gpgMailbox", own)),
            Who::Mail(own) => usable(filter::holds(NAME, &[b"<", &own[..], b">"].concat())),
            Who::PartOfMail(own) => usable(filter::holds(NAME, own)),
            Who::Grip(_) => return Err(unsupported()),
        })
    }
    fn found(&mut self, who: &Who, what: &[&str]) -> Result<Vec<Attributes>> {
        let filter = self.filter(who)?;
        let own = search(&self.space.base, BELOW, self.seconds, &filter, what);
        let (all, end) = self.client.find(&own)?;
        match end.code {
            0 | NO_ENTRY => Ok(all),
            SIZE_LIMIT if !all.is_empty() => Ok(all),
            _ => Err(refused(&end)),
        }
    }
    /// The keys that somebody means.
    pub fn keys(&mut self, who: &Who) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        for own in self.found(who, &["pgpKey"])? {
            for key in own.of("pgpKey") {
                out.extend(key);
                out.push(b'\n');
            }
        }
        Ok(out)
    }
    /// The same as an index, in the form that other key servers have for it
    /// (draft-gallagher-openpgp-hkp, section 5.2).
    pub fn index(&mut self, who: &Who) -> Result<Vec<u8>> {
        let names = [
            "pgpCertID",
            "gpgFingerprint",
            "pgpUserID",
            "pgpRevoked",
            "pgpDisabled",
            "pgpKeyCreateTime",
            "pgpKeyExpireTime",
            "pgpKeySize",
            "pgpKeyType",
        ];
        let all = self.found(who, &names)?;
        let rows: Vec<_> = all.iter().filter_map(row).collect();
        let mut out = format!("info:1:{}\n", rows.len()).into_bytes();
        out.extend(rows.concat());
        Ok(out)
    }
    /// Give the server a key, or a newer form of one.
    pub fn put(&mut self, block: &Keyblock, state: &State, raw: &[u8]) -> Result<()> {
        let Space {
            base,
            knows,
            by_print,
        } = &self.space;
        let mut name = match by_print {
            true => format!("CN={},", block.primary.hex()),
            false => format!("pgpCertID={},", block.primary.long_id()),
        }
        .into_bytes();
        name.extend(base);
        let mut all = described(block, state, raw);
        // Others have no such attributes.
        all.retain(|own| *knows || !own.0.starts_with("gpg"));
        let end = self.client.done(&replace(&name, &all), MODIFIED)?;
        if end.code != NO_ENTRY {
            return good(end);
        }
        all.retain(|own| !own.1.is_empty());
        good(self.client.done(&add(&name, &all), ADDED)?)
    }
}

/// A key of an index, with its names.
fn row(own: &Attributes) -> Option<Vec<u8>> {
    let id = |name| own.first(name).filter(|own| unhex(own).is_some());
    let id = id("gpgFingerprint").or_else(|| id("pgpCertID"))?;
    let kind = match own.first("pgpKeyType") {
        Some(b"RSA") => RSA.to_string(),
        Some(b"DSS/DH") => DSA.to_string(),
        _ => String::new(),
    };
    let text = |name| std::str::from_utf8(own.first(name)?).ok();
    let size = text("pgpKeySize").and_then(|own| own.parse::<u32>().ok());
    // A time as in RFC 4517, section 3.3.13, of the universal time zone.
    let time = |name| {
        let own = text(name)?.strip_suffix('Z')?;
        seconds(own.get(..8)?, own.get(8..)?)
    };
    let number = |own: Option<u64>| own.map_or(String::new(), |own| own.to_string());
    let is_set = |name, flag| {
        if own.first(name) == Some(b"1") {
            flag
        } else {
            ""
        }
    };
    let mut out = format!(
        "pub:{}:{kind}:{}:{}:{}:{}{}:\n",
        shown(id),
        number(size.map(u64::from)),
        number(time("pgpKeyCreateTime")),
        number(time("pgpKeyExpireTime")),
        is_set("pgpRevoked", "r"),
        is_set("pgpDisabled", "d"),
    )
    .into_bytes();
    for name in own.of("pgpUserID") {
        out.extend(b"uid:");
        for b in name {
            match b {
                b':' | b'%' | 0..=31 | 127 => out.extend(format!("%{b:02x}").bytes()),
                _ => out.push(*b),
            }
        }
        out.push(b'\n');
    }
    Some(out)
}
/// What the entry of a key has.
fn described<'a>(block: &Keyblock, state: &State, raw: &[u8]) -> Vec<Attribute<'a>> {
    let main = &block.primary;
    let flag = |own: bool| vec![if own { b"1".to_vec() } else { b"0".to_vec() }];
    let text = |own: String| vec![own.into_bytes()];
    // An entry has each value once.
    let once = |all: &mut dyn Iterator<Item = Vec<u8>>| {
        let mut out: Vec<Vec<u8>> = Vec::new();
        for own in all {
            if !own.is_empty() && !out.contains(&own) {
                out.push(own);
            }
        }
        out
    };
    let time = |own: u64| text(stamp(own).replace('T', "") + "Z");
    let kind = match main.algorithm {
        RSA => text("RSA".into()),
        DSA | ELGAMAL => text("DSS/DH".into()),
        _ => Vec::new(),
    };
    let users = || block.users.iter().filter(|own| own.is_name);
    let subs = || block.subkeys.iter().map(|own| &own.key);
    let id = main.long_id();
    vec![
        ("objectClass", text("pgpKeyInfo".into())),
        ("pgpDisabled", flag(false)),
        ("pgpRevoked", flag(state.primary.revoked.is_some())),
        (
            "pgpKeySize",
            once(
                &mut block
                    .keys()
                    .map(|own| format!("{:05}", own.size()).into_bytes()),
            ),
        ),
        ("pgpKeyType", kind),
        ("pgpKeyID", text(id[id.len() - 8..].to_owned())),
        ("pgpCertID", text(id)),
        ("pgpKeyCreateTime", time(u64::from(main.created))),
        (
            "pgpKeyExpireTime",
            state.primary.expires.map_or(Vec::new(), time),
        ),
        ("gpgFingerprint", text(main.hex())),
        ("pgpUserID", once(&mut users().map(|own| own.name.clone()))),
        (
            "gpgMailbox",
            once(&mut users().filter_map(|own| mailbox(&own.name))),
        ),
        (
            "pgpSubKeyID",
            once(&mut subs().map(|own| own.long_id().into_bytes())),
        ),
        (
            "gpgSubFingerprint",
            once(&mut subs().map(|own| own.hex().into_bytes())),
        ),
        ("pgpKey", vec![raw.to_vec()]),
    ]
}

#[test]
fn the_name_of_a_server_has_all_that_it_takes() {
    let of = |name: &str| match Place::read(name) {
        Ok(own) => {
            let some = |own: &[u8]| String::from_utf8_lossy(own).into_owned();
            let login = own.login.as_ref();
            let login = login.map_or(String::new(), |(user, word)| some(user) + "/" + &some(word));
            let base = own.base.as_deref().map_or(String::new(), some);
            let (told, port, tls) = (own.told(), own.port, own.tls);
            format!("{told} {port} {tls:?} {login} {base}")
        }
        Err(e) => e.text,
    };
    for (name, want) in [
        ("ldap://a.example", "ldap://a.example 389 Never  "),
        ("LDAPS://a.example:3/", "ldaps://a.example 3 Asked  "),
        (
            "ldaps://[::1]/dc=a,dc=b%20c????bindname=uid=me%2Cdc=a,password=x%2Cy",
            "ldaps://[::1] 389 Asked uid=me,dc=a/x,y dc=a,dc=b c",
        ),
        (
            "ldap:a.example::uid=me,ou=GnuPG Users:word::starttls",
            "ldaps://a.example 389 Asked uid=me,ou=GnuPG Users/word ",
        ),
        ("ldap:[::1]:::::ldaptls", "ldaps://[::1] 636 AtOnce  "),
        ("ldap:a:3:::dc=x:plain:", "ldap://a 3 Never  dc=x"),
        (
            "ldap:a:3::::other",
            "unknown flag in the name of the LDAP server",
        ),
        ("ldap://a:0", "Syntax error in URI"),
        ("ldap://[::1", "Syntax error in URI"),
        ("ldap:///", "Unknown host"),
        ("ldapi://a", "Not supported"),
    ] {
        assert_eq!(of(name), want, "{name}");
    }
    assert!(
        Place::is_named("Ldap://a") && !Place::is_named("ldap") && !Place::is_named("hkp:ldap")
    );
    assert_eq!(above(b"cn=a\\,b, dc=c"), Some(&b"dc=c"[..]));
    assert_eq!(above(b"dc=c"), None);
}
