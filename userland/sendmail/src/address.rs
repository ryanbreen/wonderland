//! Which addresses belong to this host, and what aliases(5) makes of them.
use crate::{message, relay::Reply};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::{self, OpenOptions},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::{Path, PathBuf},
};

/// The largest list that an alias can include.
const LIST: u64 = 1 << 20;

/// A recipient of the envelope. One that is `direct` has been through the aliases, so
/// that it does not go through them again when the queue is run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    pub address: Vec<u8>,
    pub direct: bool,
    /// What is wrong with a part of the alias, which gets no mail. It waits in the queue,
    /// apart from the mailbox of the same name, only until somebody hears of it.
    pub failed: Option<Reply>,
}
impl Recipient {
    pub fn new(address: Vec<u8>, direct: bool) -> Self {
        Self {
            address,
            direct,
            failed: None,
        }
    }
}

/// The recipients that others lead to, and their places.
pub type Found = Vec<(Recipient, Result<Place, Reply>)>;

/// Where a recipient's mail goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The mailbox of the account with this name.
    Mailbox(Vec<u8>),
    /// Another host.
    Away,
    /// /dev/null in the aliases.
    Nowhere,
}

/// The host's name as this system's addresses have it: the full name that
/// /etc/hosts gives for it, or the name itself.
pub fn host() -> io::Result<Vec<u8>> {
    let name = bu_sys::system_fields()?[1].as_bytes().to_vec();
    if name.is_empty() {
        return Err(message::invalid());
    }
    if name.contains(&b'.') {
        return Ok(name);
    }
    let hosts = fs::read("/etc/hosts").unwrap_or_default();
    let full = hosts.split(|b| *b == b'\n').find_map(|line| {
        let names: Vec<_> = bu_inet::fields(line).skip(1).collect();
        let ours = names.iter().any(|n| n.eq_ignore_ascii_case(&name));
        names
            .into_iter()
            .find(|n| ours && n.contains(&b'.') && !n.starts_with(b"localhost"))
    });
    Ok(full.map_or(name, <[u8]>::to_vec))
}

/// The names of this host, and its aliases.
pub struct Site {
    pub host: Vec<u8>,
    others: Vec<Vec<u8>>,
    /// The aliases, or why they cannot be read, which matters only for this host's mail.
    aliases: Result<Aliases, Reply>,
}

type Aliases = BTreeMap<Vec<u8>, Vec<u8>>;

impl Site {
    pub fn read(aliases: Option<&Path>) -> io::Result<Self> {
        let host = host()?;
        let mut others = vec![b"localhost".to_vec()];
        if let Some(dot) = host.iter().position(|&b| b == b'.') {
            others.push(host[..dot].to_vec());
        }
        // The class of names that mail for this host may use, one on a line.
        let more = fs::read("/etc/mail/local-host-names").unwrap_or_default();
        others.extend(
            more.split(|&b| b == b'\n')
                .map(|line| line.split(|&b| b == b'#').next().unwrap_or_default())
                .map(|line| line.trim_ascii().to_vec())
                .filter(|line| !line.is_empty()),
        );
        let found = default_aliases();
        let path = aliases.unwrap_or(&found);
        let aliases = match fs::read(path) {
            Ok(text) => Ok(parse(&text).0),
            Err(e) if aliases.is_none() && e.kind() == io::ErrorKind::NotFound => {
                Ok(Aliases::new())
            }
            Err(e) => Err(Reply::ours(451, &format!("4.3.0 {}", named(path, &e)))),
        };
        Ok(Self {
            host,
            others,
            aliases,
        })
    }

    /// The part before the domain, if the address is one of this host's.
    pub fn local<'a>(&self, address: &'a [u8]) -> Option<&'a [u8]> {
        let Some(at) = address.iter().rposition(|&b| b == b'@') else {
            return Some(address);
        };
        let domain = &address[at + 1..];
        let literal = domain
            .strip_prefix(b"[")
            .and_then(|d| d.strip_suffix(b"]"))
            .and_then(bu_inet::parse_ip)
            .is_some_and(|ip| ip.is_loopback());
        let ours = literal
            || domain.eq_ignore_ascii_case(&self.host)
            || self.others.iter().any(|n| n.eq_ignore_ascii_case(domain));
        ours.then_some(&address[..at])
    }

    /// The address with this host's name, if it has no domain.
    pub fn qualify(&self, address: &[u8]) -> Vec<u8> {
        if address.is_empty() || address.contains(&b'@') {
            address.to_vec()
        } else {
            [address, b"@", &self.host].concat()
        }
    }

    /// Where the mail of a recipient goes. Several recipients can lead to one place.
    pub fn resolve(&self, recipient: &Recipient, found: &mut Found) {
        if let Some(reply) = &recipient.failed {
            add(found, recipient.clone(), Err(reply.clone()));
            return;
        }
        let mut own = Vec::new();
        match self.follow(
            &recipient.address,
            recipient.direct,
            &mut Vec::new(),
            &mut own,
        ) {
            Ok(()) => {
                for (recipient, place) in own {
                    add(found, recipient, place);
                }
            }
            // The whole alias waits, and goes through the aliases again. Those of its
            // members that can be read would otherwise get the message twice.
            Err(reply) => found.push((recipient.clone(), Err(reply))),
        }
    }

    /// The error is that of a file that cannot be read now.
    fn follow(
        &self,
        address: &[u8],
        direct: bool,
        passed: &mut Vec<Vec<u8>>,
        found: &mut Found,
    ) -> Result<(), Reply> {
        let Some(name) = self.local(address) else {
            let recipient = Recipient::new(address.to_vec(), true);
            add(found, recipient, Ok(Place::Away));
            return Ok(());
        };
        let name = unquoted(name);
        let key = name.to_ascii_lowercase();
        let detail = key.iter().position(|&b| b == b'+').unwrap_or(key.len());
        // A name that its own alias leads back to means the mailbox.
        let aliases = match &self.aliases {
            Err(reply) if !direct => return Err(reply.clone()),
            aliases => aliases.as_ref().ok(),
        };
        let known = [&key[..], &key[..detail]].into_iter().find_map(|key| {
            let value = aliases?.get(key)?;
            (!direct && !passed.iter().any(|p| p == key)).then(|| (key.to_vec(), value))
        });
        if let Some((key, value)) = known {
            passed.push(key);
            for item in items(value) {
                self.member(&item, &name, passed, found)?;
            }
            passed.pop();
            return Ok(());
        }
        // Alice and alice are one person when they lead to one account.
        let (name, place) = match mailbox(&name) {
            Some(account) => {
                let name = [&account[..], &name[account.len()..]].concat();
                (name, Ok(Place::Mailbox(account)))
            }
            None => (name, Err(Reply::ours(550, "5.1.1 User unknown"))),
        };
        add(found, Recipient::new(self.qualify(&name), true), place);
        Ok(())
    }

    /// One of the addresses that an alias stands for.
    fn member(
        &self,
        item: &[u8],
        alias: &[u8],
        passed: &mut Vec<Vec<u8>>,
        found: &mut Found,
    ) -> Result<(), Reply> {
        let refuse = |code, text: String| {
            let text = format!("{text} in the alias of {}", String::from_utf8_lossy(alias));
            Reply::ours(code, &text)
        };
        let end = |found: &mut Found, place: Result<Place, Reply>| {
            let recipient = Recipient {
                failed: place.as_ref().err().cloned(),
                ..Recipient::new(self.qualify(alias), true)
            };
            add(found, recipient, place);
            Ok(())
        };
        if item == b"/dev/null" {
            return end(found, Ok(Place::Nowhere));
        }
        if let Some(path) = item.strip_prefix(b":include:") {
            let path = path.trim_ascii();
            let text = match list(Path::new(OsStr::from_bytes(path))) {
                Ok(text) => text,
                Err(e) => {
                    let path = String::from_utf8_lossy(path);
                    let text = format!(".2.4 {path}: {}", bu_diag::file_error(&e));
                    // A list that is not there does not hold up the other members.
                    return match e.kind() {
                        io::ErrorKind::NotFound | io::ErrorKind::InvalidData => {
                            end(found, Err(refuse(554, format!("5{text}"))))
                        }
                        _ => Err(refuse(451, format!("4{text}"))),
                    };
                }
            };
            for line in text.split(|&b| b == b'\n').map(<[u8]>::trim_ascii) {
                if line.starts_with(b"#") {
                    continue;
                }
                for item in items(line) {
                    // A list names people. It does not lead to another list.
                    if item.starts_with(b":include:") {
                        let text = "5.3.5 a list inside a list".to_string();
                        end(found, Err(refuse(554, text)))?;
                    } else {
                        self.member(&item, alias, passed, found)?;
                    }
                }
            }
            return Ok(());
        }
        if matches!(item.first(), Some(b'/' | b'|')) {
            let text = "5.3.5 a file or a program, which gets no mail here,".to_string();
            return end(found, Err(refuse(554, text)));
        }
        if let Some(name) = item.strip_prefix(b"\\") {
            return self.follow(name, true, passed, found);
        }
        let mut addresses = Vec::new();
        if message::addresses(item, &mut addresses).is_err() {
            let text = "5.1.3 a wrong address".to_string();
            return end(found, Err(refuse(553, text)));
        }
        for address in addresses {
            self.follow(&address, false, passed, found)?;
        }
        Ok(())
    }
}

/// Read a list of addresses. A named pipe would hold up the queue, and a device can go
/// on without an end.
fn list(path: &Path) -> io::Result<Vec<u8>> {
    let wrong = |text| Err(io::Error::new(io::ErrorKind::InvalidData, text));
    let mut options = OpenOptions::new();
    let flags = bu_sys::OpenFlags::NONBLOCK as i32;
    let file = options.read(true).custom_flags(flags).open(path)?;
    if !file.metadata()?.is_file() {
        return wrong("not a plain file");
    }
    let mut text = Vec::new();
    file.take(LIST + 1).read_to_end(&mut text)?;
    if text.len() as u64 > LIST {
        return wrong("larger than 1 MiB");
    }
    Ok(text)
}

/// Who gets the message at this place. /dev/null is nobody, though it goes by the name of
/// the alias that leads there, which can be that of a mailbox too.
pub fn person((to, place): &(Recipient, Result<Place, Reply>)) -> Option<&Vec<u8>> {
    matches!(place, Ok(Place::Mailbox(_) | Place::Away)).then_some(&to.address)
}

pub fn add(found: &mut Found, recipient: Recipient, place: Result<Place, Reply>) {
    let one = (recipient, place);
    if !found.contains(&one) {
        found.push(one);
    }
}

/// The account that a name means: the name itself, in small letters, or without what
/// follows a plus sign.
fn mailbox(name: &[u8]) -> Option<Vec<u8>> {
    let small = name.to_ascii_lowercase();
    let detail = name.iter().position(|&b| b == b'+');
    let names = [name, &small, &small[..detail.unwrap_or(small.len())]];
    let plain = |n: &&&[u8]| !n.is_empty() && !n.starts_with(b".") && !n.contains(&b'/');
    let found = names
        .iter()
        .filter(plain)
        .find(|n| bu_sys::acl::user_id(n).is_some());
    found.map(|n| n.to_vec())
}

/// A local part without the quotation marks that it does not need to be found.
fn unquoted(name: &[u8]) -> Vec<u8> {
    let Some(inner) = name.strip_prefix(b"\"").and_then(|n| n.strip_suffix(b"\"")) else {
        return name.to_vec();
    };
    let mut out = Vec::new();
    let mut bytes = inner.iter();
    while let Some(&b) = bytes.next() {
        out.push(if b == b'\\' {
            *bytes.next().unwrap_or(&b)
        } else {
            b
        });
    }
    out
}

/// Debian keeps the aliases in both places, and one is a link to the other.
pub fn default_aliases() -> PathBuf {
    ["/etc/mail/aliases", "/etc/aliases"]
        .into_iter()
        .map(PathBuf::from)
        .find(|p| p.exists())
        .unwrap_or_else(|| "/etc/aliases".into())
}

pub fn named(path: &Path, error: &io::Error) -> io::Error {
    let text = format!("{}: {}", path.display(), bu_diag::file_error(error));
    io::Error::new(error.kind(), text)
}

/// What is wrong with a line of the aliases.
pub enum Wrong {
    NoColon,
    NoValue(Vec<u8>),
    /// The later line counts.
    Again(Vec<u8>),
}

/// The aliases by name in small letters, and the lines that are wrong.
pub fn parse(text: &[u8]) -> (Aliases, Vec<(usize, Wrong)>) {
    let mut lines: Vec<(usize, Vec<u8>)> = Vec::new();
    for (number, line) in text.split(|&b| b == b'\n').enumerate() {
        if line.trim_ascii().is_empty() || line.starts_with(b"#") {
            continue;
        }
        match lines.last_mut() {
            Some((_, last)) if matches!(line[0], b' ' | b'\t') => {
                last.push(b' ');
                last.extend_from_slice(line.trim_ascii());
            }
            _ => lines.push((number + 1, line.trim_ascii().to_vec())),
        }
    }
    let mut aliases = Aliases::new();
    let mut wrong = Vec::new();
    for (number, line) in lines {
        let mut quoted = false;
        let colon = line.iter().position(|&b| {
            quoted ^= b == b'"';
            b == b':' && !quoted
        });
        let Some(colon) = colon else {
            wrong.push((number, Wrong::NoColon));
            continue;
        };
        let name = unquoted(line[..colon].trim_ascii());
        let value = line[colon + 1..].trim_ascii();
        if value.is_empty() {
            wrong.push((number, Wrong::NoValue(name)));
            continue;
        }
        let key = name.to_ascii_lowercase();
        if aliases.insert(key, value.to_vec()).is_some() {
            wrong.push((number, Wrong::Again(name)));
        }
    }
    (aliases, wrong)
}

/// The members of an alias, between the commas that stand outside quotation marks. A
/// program or file loses the marks around it.
fn items(value: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new()];
    let (mut quoted, mut escaped) = (false, false);
    for &b in value {
        if b == b',' && !quoted {
            out.push(Vec::new());
            continue;
        }
        if !escaped && b == b'"' {
            quoted = !quoted;
        }
        escaped = b == b'\\' && !escaped;
        if let Some(last) = out.last_mut() {
            last.push(b);
        }
    }
    out.iter()
        .map(|item| item.trim_ascii())
        .filter(|item| !item.is_empty())
        .map(|item| {
            let special = [&b"\"|"[..], b"\"/", b"\":include:"];
            if special.iter().any(|s| item.starts_with(s)) {
                unquoted(item)
            } else {
                item.to_vec()
            }
        })
        .collect()
}

/// The value of an address field, with this host's name on each address that has no
/// domain. A value that is no address list stays as it is.
pub fn complete(value: &[u8], host: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    // Where the name goes if the address turns out to have no domain.
    let mut end = None;
    let (mut words, mut domain, mut angle, mut gap) = (0, false, false, false);
    let (mut quote, mut comment, mut escaped) = (None, 0, false);
    let finish = |out: &mut Vec<u8>, end: &mut Option<usize>, plain: bool| {
        if let Some(at) = end.take().filter(|_| plain) {
            out.splice(at..at, [b"@", host].concat());
        }
    };
    for &b in value {
        if escaped {
            escaped = false;
        } else if b == b'\\' {
            escaped = true;
        } else if comment > 0 {
            match b {
                b'(' => comment += 1,
                b')' => comment -= 1,
                _ => {}
            }
            out.push(b);
            continue;
        } else if quote.is_some() {
            if quote == Some(b) {
                quote = None;
            }
        } else {
            match b {
                b'(' => {
                    comment = 1;
                    out.push(b);
                    gap = true;
                    continue;
                }
                b',' | b';' if !angle => {
                    finish(&mut out, &mut end, words == 1 && !domain);
                    (words, domain, gap) = (0, false, false);
                    out.push(b);
                    continue;
                }
                b':' if !angle => {
                    (end, words, domain, gap) = (None, 0, false, false);
                    out.push(b);
                    continue;
                }
                b'<' => {
                    (end, words, domain, angle, gap) = (None, 0, false, true, false);
                    out.push(b);
                    continue;
                }
                b'>' => {
                    finish(&mut out, &mut end, words == 1 && !domain);
                    // Nothing after it is an address until the next comma.
                    (words, angle) = (2, false);
                    out.push(b);
                    continue;
                }
                b' ' | b'\t' | b'\r' | b'\n' => {
                    out.push(b);
                    gap = true;
                    continue;
                }
                b'@' => domain = true,
                b'"' => quote = Some(b'"'),
                b'[' => quote = Some(b']'),
                _ => {}
            }
        }
        if gap || words == 0 {
            words += 1;
            gap = false;
        }
        out.push(b);
        end = Some(out.len());
    }
    if comment > 0 || angle || escaped || quote.is_some() {
        return value.to_vec();
    }
    finish(&mut out, &mut end, words == 1 && !domain);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_get_the_host() {
        for (value, expected) in [
            ("nobody, root", "nobody@h, root@h"),
            ("a b <bin>", "a b <bin@h>"),
            (
                "\"Quoted, N\" <bin>, plain (com, ment),\r\n grp: root, nobody;, a@b, <root>",
                "\"Quoted, N\" <bin@h>, plain@h (com, ment),\r\n grp: root@h, nobody@h;, a@b, <root@h>",
            ),
            ("undisclosed-recipients:;", "undisclosed-recipients:;"),
            ("root (Cron Daemon)", "root@h (Cron Daemon)"),
            ("<>", "<>"),
            ("Joe Doe", "Joe Doe"),
            ("broken <", "broken <"),
        ] {
            let got = complete(value.as_bytes(), b"h");
            assert_eq!(String::from_utf8_lossy(&got), expected, "{value}");
        }
    }

    fn site(aliases: &str) -> Site {
        Site {
            host: b"here.example".to_vec(),
            others: vec![b"localhost".to_vec(), b"here".to_vec()],
            aliases: Ok(parse(aliases.as_bytes()).0),
        }
    }

    fn resolve(site: &Site, address: &str) -> Vec<(String, String)> {
        let mut found = Vec::new();
        site.resolve(&Recipient::new(address.into(), false), &mut found);
        found
            .into_iter()
            .map(|(r, place)| {
                let place = match place {
                    Ok(Place::Mailbox(name)) => format!("box {}", String::from_utf8_lossy(&name)),
                    Ok(Place::Away) => "away".into(),
                    Ok(Place::Nowhere) => "nowhere".into(),
                    Err(reply) => reply.to_string(),
                };
                (String::from_utf8(r.address).unwrap(), place)
            })
            .collect()
    }

    /// macOS takes ROOT for the name of an account too.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn one_account_is_one_person() {
        let site = site("all: ROOT, root, Root+List\n");
        let boxes = [
            ("root@here.example", "box root"),
            ("root+List@here.example", "box root"),
        ];
        let boxes = boxes.map(|(a, b)| (a.to_string(), b.to_string()));
        assert_eq!(resolve(&site, "all"), boxes);
    }

    /// Nobody of the alias gets the message, and all of it is tried again.
    #[test]
    fn a_file_that_cannot_be_read_now_holds_the_whole_alias() {
        let loops = std::env::temp_dir().join(format!("sendmail-list-{}", std::process::id()));
        std::os::unix::fs::symlink(&loops, &loops).unwrap();
        let text = format!(
            "mix: root, inner\ninner: x@far.example, :include:{}\ngone: root, :include:/no/list\n",
            loops.display()
        );
        let mut site = site(&text);
        let look = |site: &Site, address: &str| {
            let mut found = Vec::new();
            let recipient = Recipient::new(address.into(), false);
            site.resolve(&recipient, &mut found);
            (recipient, found)
        };
        let (recipient, found) = look(&site, "mix");
        fs::remove_file(loops).unwrap();
        assert_eq!(found.len(), 1);
        assert!(found[0].0 == recipient && found[0].1.as_ref().is_err_and(Reply::later));

        // One that does not exist is wrong for good.
        let found = resolve(&site, "gone");
        assert_eq!(found[0].1, "box root");
        assert!(found[1].1.starts_with("554 5.2.4 /no/list: "), "{found:?}");

        site.aliases = Err(Reply::ours(451, "4.3.0 no"));
        let (recipient, found) = look(&site, "\"a@b\"@here");
        assert!(found.len() == 1 && found[0].0 == recipient);
    }

    /// What is wrong with a part of an alias, and what goes to /dev/null, does not take the
    /// place of the mailbox of the same name.
    #[test]
    fn an_alias_that_names_itself_keeps_its_mailbox() {
        let site = site(
            "root: :include:/no/list, :include:/no/other, \\root\n\
             daemon: /dev/null, \"|cat\", \\daemon\n",
        );
        let found = resolve(&site, "root");
        assert_eq!(found.len(), 3, "{found:?}");
        assert!(found[0].1.starts_with("554 5.2.4 /no/list: "), "{found:?}");
        assert!(found[1].1.starts_with("554 5.2.4 /no/other: "), "{found:?}");
        assert_eq!(found[2].1, "box root");
        let found = resolve(&site, "daemon");
        assert_eq!(found.len(), 3, "{found:?}");
        assert_eq!(
            (&found[0].1[..], &found[2].1[..]),
            ("nowhere", "box daemon")
        );

        // Trying it again tells of the failure, and gives the mailbox no second copy.
        let mut found = Vec::new();
        site.resolve(&Recipient::new(b"root".to_vec(), false), &mut found);
        let (failed, place) = found.swap_remove(0);
        let mut again = Vec::new();
        site.resolve(&failed, &mut again);
        assert_eq!(again, [(failed, place)]);
    }

    #[test]
    fn aliases_lead_to_mailboxes_and_other_hosts() {
        let site = site(
            "team: ROOT,\n  out@far.example, \\root\nroot: root, boss@far.example\nnull: /dev/null\n\
             prog: \"|cat, x\"\nloop: pool\npool: loop\n",
        );
        let to = |a: &str, p: &str| (a.to_string(), p.to_string());
        let root = to("root@here.example", "box root");
        assert_eq!(
            resolve(&site, "team@HERE"),
            [
                root.clone(),
                to("boss@far.example", "away"),
                to("out@far.example", "away")
            ]
        );
        assert_eq!(resolve(&site, "Root+tag@[127.0.0.1]")[0], root);
        assert_eq!(resolve(&site, "null"), [to("null@here.example", "nowhere")]);
        assert!(resolve(&site, "prog")[0]
            .1
            .starts_with("554 5.3.5 a file or a program"));
        assert!(resolve(&site, "loop")[0]
            .1
            .starts_with("550 5.1.1 User unknown"));
        assert_eq!(
            resolve(&site, "x@far.example"),
            [to("x@far.example", "away")]
        );
    }
}
