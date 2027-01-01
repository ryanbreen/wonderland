//! Which addresses belong to this host, and what aliases(5) makes of them.
use crate::{
    message,
    relay::Reply,
    rights::{self, Unread},
    settings::Settings,
    tables::{Tables, Way},
};
use bu_sys::accounts::{self, User};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// A recipient of the envelope. One that is `direct` has been through the aliases, so
/// that it does not go through them again when the queue is run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Recipient {
    pub address: Vec<u8>,
    pub direct: bool,
    /// With -n, nobody whom its .forward file leads to goes through the aliases either.
    pub plain: bool,
    /// The mailbox itself, without the .forward file of its user.
    pub last: bool,
    /// What the queue calls the file or the program that this stands for. The address is that
    /// of the alias or the user whose list names it, who can have a mailbox too.
    pub called: Option<Vec<u8>>,
    /// What is wrong with a part of the alias, which gets no mail. It waits in the queue,
    /// apart from the mailbox of the same name, only until somebody hears of it.
    pub failed: Option<Reply>,
    /// Whose alias or .forward file leads here, if only that can say so again. That one waits
    /// in the queue instead, so the queue names no files, no programs, and no users for them.
    pub source: Option<Box<Recipient>>,
    /// What the sender wants to hear about this one, and its first address, if a mail server
    /// was told so (RFC 3461). What it leads to has the same.
    pub notify: Option<String>,
    pub original: Option<Vec<u8>>,
}
impl Recipient {
    pub fn new(address: Vec<u8>, direct: bool) -> Self {
        Self {
            address,
            direct,
            plain: false,
            last: false,
            called: None,
            failed: None,
            source: None,
            notify: None,
            original: None,
        }
    }
    fn wishes(&mut self, other: &Self) {
        self.notify.clone_from(&other.notify);
        self.original.clone_from(&other.original);
    }
    /// Who waits in the queue when this one does.
    pub fn waiting(&self) -> &Self {
        self.source.as_deref().unwrap_or(self)
    }
    /// What the queue calls it once somebody was told that it gets no mail.
    pub fn told(&self) -> Vec<u8> {
        match (&self.called, &self.failed) {
            (Some(name), _) => name.clone(),
            (None, Some(why)) => format!("!{why}").into_bytes(),
            (None, None) => self.address.clone(),
        }
    }
}

/// A recipient that another one leads to, and its place.
pub type Stop = (Recipient, Result<Place, Reply>);
/// Several of them, where each has its name.
#[derive(Default)]
pub struct Found {
    pub stops: Vec<Stop>,
    names: BTreeMap<Vec<u8>, usize>,
}

/// Where a recipient's mail goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    /// The mailbox of the account with this name.
    Mailbox(Vec<u8>),
    /// Another host.
    Away,
    /// /dev/null in the aliases.
    Nowhere,
    /// The file with this path.
    File(Vec<u8>, Rights),
    /// The program that this command starts.
    Program(Vec<u8>, Rights),
}

/// The user whose rights a file or a program gets, and the folder that a program starts in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rights {
    pub user: User,
    pub folder: PathBuf,
}

/// A list of addresses that is being read.
struct Origin {
    /// What a report calls it.
    name: String,
    /// The user of its files and programs, or why there is none.
    rights: Result<Rights, String>,
    /// The user who reads the lists that it includes too, if it is that user's own.
    own: Option<User>,
    alias: Vec<u8>,
}

/// The way from a recipient to the places.
struct Walk {
    /// The recipient in the envelope, or the user of the first .forward file.
    source: Recipient,
    forwarded: bool,
    /// The aliases and the .forward files on the way.
    passed: Vec<Vec<u8>>,
    /// The .forward file that is being read led back to an earlier user.
    back: bool,
    found: Found,
    /// How often it came to a place, or to a reason why there is none.
    ends: usize,
}

/// The host's name as this system's addresses have it: the full name that
/// /etc/hosts gives for it, or the name itself. The second value says why nobody knows whether
/// there is a full name.
fn host() -> io::Result<(Vec<u8>, Result<(), Reply>)> {
    let name = bu_sys::system_fields()?[1].as_bytes().to_vec();
    if name.is_empty() {
        return Err(message::invalid());
    }
    if name.contains(&b'.') {
        return Ok((name, Ok(())));
    }
    let (hosts, known) = names(Path::new("/etc/hosts"));
    let full = hosts.split(|b| *b == b'\n').find_map(|line| {
        let names: Vec<_> = bu_inet::fields(line).skip(1).collect();
        let ours = names.iter().any(|n| n.eq_ignore_ascii_case(&name));
        names
            .into_iter()
            .find(|n| ours && n.contains(&b'.') && !n.starts_with(b"localhost"))
    });
    Ok((full.map_or(name, <[u8]>::to_vec), known))
}

/// A file with names of this host, which does not need to exist, and why it cannot be read.
pub fn names(path: &Path) -> (Vec<u8>, Result<(), Reply>) {
    match fs::read(path) {
        Ok(text) => (text, Ok(())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => (Vec::new(), Ok(())),
        Err(e) => (Vec::new(), Err(unread(path, &e))),
    }
}
pub fn unread(path: &Path, e: &io::Error) -> Reply {
    Reply::ours(451, &format!("4.3.0 {}", named(path, e)))
}

/// More names of this host.
pub const NAMES: &str = "/etc/mail/local-host-names";

/// The names of this host, and its aliases.
pub struct Site {
    pub host: Vec<u8>,
    others: Vec<Vec<u8>>,
    /// Why there can be more names. Mail for one that is not known waits then, because a relay
    /// would get what is for this host.
    known: Result<(), Reply>,
    /// The aliases, or why they cannot be read, which matters only for this host's mail.
    aliases: Result<Aliases, Reply>,
    pub tables: Tables,
}

type Aliases = BTreeMap<Vec<u8>, Vec<u8>>;

impl Site {
    pub fn read(aliases: Option<&Path>, settings: &Settings) -> io::Result<Self> {
        let (host, known) = host()?;
        let mut others = vec![b"localhost".to_vec()];
        if let Some(dot) = host.iter().position(|&b| b == b'.') {
            others.push(host[..dot].to_vec());
        }
        // The class of names that mail for this host may use, one on a line.
        let (more, all) = settings.names.read(Some(Path::new(NAMES)));
        others.extend(more);
        let found = default_aliases();
        let path = aliases.unwrap_or(&found);
        let aliases = match fs::read(path) {
            Ok(text) => Ok(parse(&text).0),
            Err(e) if aliases.is_none() && e.kind() == io::ErrorKind::NotFound => {
                Ok(Aliases::new())
            }
            Err(e) => Err(unread(path, &e)),
        };
        Ok(Self {
            host,
            others,
            known: known.and(all),
            aliases,
            tables: Tables::read(settings),
        })
    }

    /// Whether a domain is one of the names of this host.
    pub fn is_own(&self, domain: &[u8]) -> bool {
        domain.eq_ignore_ascii_case(&self.host)
            || self.others.iter().any(|n| n.eq_ignore_ascii_case(domain))
    }

    /// Whether this host takes mail for an address, as far as it knows, after the tables had their
    /// say. The error is what the sender hears.
    pub fn takes(&self, address: &[u8]) -> Result<(), Reply> {
        let led = self.lead(address, &is_account)?;
        led.map(drop).map_err(|name| nobody(&name, &accounts::database::find_user))
    }

    /// Where the delivery takes an address first, or the name that it leads to and nobody here has.
    /// The error is that of a table or of the aliases.
    fn lead(&self, address: &[u8], exists: &dyn Fn(&[u8]) -> bool) -> Result<Result<Lead, Vec<u8>>, Reply> {
        let led = self.tables.person(address, |name| self.is_own(name))?;
        let address = led.as_deref().unwrap_or(address);
        // After a backslash the name means the mailbox.
        let (last, address) = match address.strip_prefix(b"\\") {
            Some(address) => (true, address),
            None => (false, address),
        };
        let name = match self.local(address) {
            Some(name) => unquoted(name),
            None => match self.tables.way(address)? {
                Some(Way::Here(name)) => unquoted(&name),
                _ => return Ok(Ok(Lead::Away(self.plain(address)))),
            },
        };
        if !last {
            let aliases = self.aliases.as_ref().map_err(Clone::clone)?;
            if let Some((key, _)) = alias(aliases, &name, |_| true) {
                return Ok(Ok(Lead::Alias(key)));
            }
        }
        Ok(mailbox(&name, exists).map(Lead::Account).ok_or(name))
    }

    /// The name and the domain of an address, with this host's if it has none. A domain has no case.
    fn plain(&self, address: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let at = address.iter().rposition(|&b| b == b'@');
        let domain = at.map_or(&self.host[..], |at| &address[at + 1..]);
        (unquoted(&address[..at.unwrap_or(address.len())]), domain.to_ascii_lowercase())
    }

    /// Whether two addresses are those of one recipient: they have the same name, but for capitals, and
    /// the delivery takes both to the same alias, account, or address elsewhere.
    pub fn same(&self, one: &[u8], other: &[u8]) -> bool {
        self.same_among(one, other, &is_account)
    }
    fn same_among(&self, one: &[u8], other: &[u8], exists: &dyn Fn(&[u8]) -> bool) -> bool {
        let (plain, other_plain) = (self.plain(one), self.plain(other));
        // Most are two people, which is seen at once.
        if !plain.0.eq_ignore_ascii_case(&other_plain.0) {
            return false;
        }
        // One address has one way, also while nobody can say which.
        plain == other_plain || matches!((self.lead(one, exists), self.lead(other, exists)),
            (Ok(Ok(lead)), Ok(Ok(other))) if lead == other)
    }

    /// Whose name a message for a list goes out under, and who hears of its members: the alias
    /// owner-NAME, or the one address that it stands for.
    pub fn owner(&self, to: &Recipient) -> Option<Vec<u8>> {
        if to.direct || to.plain || to.failed.is_some() {
            return None;
        }
        let Ok(Ok(Lead::Alias(list))) = self.lead(&to.address, &is_account) else { return None };
        let name = [b"owner-", &list[..]].concat();
        let value = items(self.aliases.as_ref().ok()?.get(&name)?);
        let mut one = Vec::new();
        if let [item] = value.as_slice() {
            let special = matches!(item[0], b'/' | b'|' | b':' | b'\\');
            if !special && message::addresses(item, &mut one).is_err() {
                one.clear();
            }
        }
        Some(self.qualify(if let [one] = one.as_slice() { one } else { &name }))
    }

    /// Whether virtusertable has a line for the address.
    pub fn stands_for(&self, address: &[u8]) -> bool {
        !matches!(self.tables.person(address, |name| self.is_own(name)), Ok(None))
    }

    /// Whether the address can be one of this host's.
    pub fn maybe_local(&self, address: &[u8]) -> bool {
        self.known.is_err() || self.local(address).is_some()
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
        (literal || self.is_own(domain)).then_some(&address[..at])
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
            found.add(recipient.clone(), Err(reply.clone()));
            return;
        }
        let mut bare = recipient.clone();
        bare.wishes(&Recipient::new(Vec::new(), false));
        let mut walk = Walk {
            source: bare,
            forwarded: false,
            passed: Vec::new(),
            back: false,
            found: Found::default(),
            ends: 0,
        };
        match self.follow(&recipient.address, recipient, &mut walk) {
            Ok(()) => {
                for (mut one, place) in walk.found.stops {
                    one.wishes(recipient);
                    if let Some(source) = &mut one.source {
                        source.wishes(recipient);
                    }
                    found.add(one, place);
                }
            }
            // The whole alias waits, and goes through the aliases again. Those of its
            // members that can be read would otherwise get the message twice.
            Err(reply) => found.add(recipient.clone(), Err(reply)),
        }
    }

    /// The error is that of a file that cannot be read now.
    fn follow(&self, address: &[u8], how: &Recipient, walk: &mut Walk) -> Result<(), Reply> {
        // The tables come first. One that a line refuses, or whose table cannot be read, waits or
        // goes back alone, and asks the table again.
        let given = Recipient::new(address.to_vec(), how.direct);
        let led = match self.tables.person(address, |name| self.is_own(name)) {
            _ if how.direct || how.last => None,
            Ok(led) => led,
            Err(reply) => {
                walk.add(given, Err(reply), false);
                return Ok(());
            }
        };
        let address = led.as_deref().unwrap_or(address);
        // After a backslash the name means the mailbox.
        let (last, address) = match address.strip_prefix(b"\\") {
            Some(address) => (true, address),
            None => (how.last, address),
        };
        let name = match self.local(address) {
            Some(name) => unquoted(name),
            None => {
                self.known.clone()?;
                match self.tables.way(address) {
                    Ok(Some(Way::Here(name))) => name,
                    Ok(_) => {
                        walk.add(Recipient::new(address.to_vec(), true), Ok(Place::Away), false);
                        return Ok(());
                    }
                    Err(reply) => {
                        walk.add(given, Err(reply), false);
                        return Ok(());
                    }
                }
            }
        };
        let direct = how.direct || last || walk.source.plain;
        // A name that its own alias leads back to means the mailbox.
        let known = match &self.aliases {
            _ if direct => None,
            Err(reply) => return Err(reply.clone()),
            Ok(aliases) => alias(aliases, &name, |key| !walk.passed.iter().any(|p| p == key)),
        };
        if let Some((key, value)) = known {
            walk.passed.push(key);
            let shown = String::from_utf8_lossy(&name).into_owned();
            let user = rights::usual().ok_or("nobody here has the rights for it".to_string());
            let origin = Origin {
                name: format!("the alias of {shown}"),
                rights: user.map(|user| Rights {
                    user,
                    folder: "/".into(),
                }),
                own: None,
                alias: name,
            };
            let before = walk.ends;
            for item in items(value) {
                self.member(&item, &origin, walk)?;
            }
            walk.passed.pop();
            if walk.ends == before {
                // Nobody else would hear that the message is lost.
                let text = format!("5.3.5 {} leads to nobody", origin.name);
                self.fail(&origin, Reply::ours(554, &text), walk);
            }
            return Ok(());
        }
        // Alice and alice are one person when they lead to one account.
        let Some(account) = mailbox(&name, &is_account) else {
            let place = Err(nobody(&name, &accounts::database::find_user));
            walk.add(Recipient::new(self.qualify(&name), true), place, false);
            return Ok(());
        };
        let name = [&account[..], &name[account.len()..]].concat();
        let recipient = Recipient {
            last,
            plain: walk.source.plain,
            ..Recipient::new(self.qualify(&name), true)
        };
        if !last && self.forward(&account, &recipient, walk)? {
            return Ok(());
        }
        walk.add(recipient, Ok(Place::Mailbox(account)), false);
        Ok(())
    }

    /// Follow the .forward file of a user, if there is one that counts and leads somewhere.
    fn forward(
        &self,
        account: &[u8],
        recipient: &Recipient,
        walk: &mut Walk,
    ) -> Result<bool, Reply> {
        // No alias has this name.
        let mark = [b":", account].concat();
        if walk.passed.contains(&mark) {
            let last = walk.passed.iter().rfind(|name| name.starts_with(b":"));
            walk.back |= last != Some(&mark);
            return Ok(false);
        }
        match accounts::user(account) {
            Some(user) => self.forward_of(&user, recipient, walk),
            None => Ok(false),
        }
    }

    fn forward_of(
        &self,
        user: &User,
        recipient: &Recipient,
        walk: &mut Walk,
    ) -> Result<bool, Reply> {
        let account = &user.name[..];
        let mark = [b":", account].concat();
        let found = rights::forward(user, &self.host).map_err(|e| {
            let name = String::from_utf8_lossy(account);
            let e = bu_diag::file_error(&e);
            Reply::ours(451, &format!("4.2.4 the .forward file of {name}: {e}"))
        })?;
        let Some((path, list)) = found else {
            return Ok(false);
        };
        let origin = Origin {
            name: path.display().to_string(),
            rights: rights_of(user, PathBuf::from(OsStr::from_bytes(&user.home))),
            own: Some(user.clone()),
            alias: account.to_vec(),
        };
        let ends = walk.ends;
        let first = !std::mem::replace(&mut walk.forwarded, true);
        let before = first.then(|| std::mem::replace(&mut walk.source, recipient.clone()));
        walk.passed.push(mark);
        for item in members(&list.text) {
            self.member(&item, &origin, walk)?;
        }
        walk.passed.pop();
        // Two who forward to each other both keep the message.
        if std::mem::take(&mut walk.back) {
            walk.add(
                recipient.clone(),
                Ok(Place::Mailbox(account.to_vec())),
                false,
            );
        }
        if let Some(before) = before {
            walk.source = before;
            walk.forwarded = false;
        }
        // A file with nothing but comments leaves the mail in the mailbox.
        Ok(walk.ends > ends)
    }

    /// Note that a part of a list gets no mail.
    fn fail(&self, origin: &Origin, reply: Reply, walk: &mut Walk) {
        let recipient = Recipient {
            failed: Some(reply.clone()),
            ..Recipient::new(self.qualify(&origin.alias), true)
        };
        walk.add(recipient, Err(reply), false);
    }

    /// One of the addresses that a list stands for.
    fn member(&self, item: &[u8], origin: &Origin, walk: &mut Walk) -> Result<(), Reply> {
        let refuse = |code, text: String| Reply::ours(code, &format!("{text} in {}", origin.name));
        let end = |walk: &mut Walk, reply| {
            self.fail(origin, reply, walk);
            Ok(())
        };
        if item == b"/dev/null" {
            let recipient = Recipient::new(self.qualify(&origin.alias), true);
            walk.add(recipient, Ok(Place::Nowhere), false);
            return Ok(());
        }
        if let Some(path) = item.strip_prefix(b":include:") {
            let path = Path::new(OsStr::from_bytes(path.trim_ascii()));
            let shown = path.display();
            let read = match &origin.own {
                Some(user) => rights::list_of(user, path, true),
                None => rights::list_of_system(path),
            };
            let list = match read {
                Ok(list) => list,
                // A list that is not there does not hold up the other members.
                Err(Unread::Never(why)) => {
                    let text = format!("5.2.4 {shown}: {why}");
                    return end(walk, refuse(554, text));
                }
                Err(Unread::Later(e)) => {
                    let text = format!("4.2.4 {shown}: {}", bu_diag::file_error(&e));
                    return Err(refuse(451, text));
                }
            };
            let user = origin.rights.as_ref().map(|rights| rights.user.uid);
            // The files and programs of a list are those of its owner.
            let rights = if list.shared {
                Err("other users can change the list".into())
            } else if list.owner == 0 || user == Ok(list.owner) {
                origin.rights.clone()
            } else if origin.own.is_some() {
                Err("the list belongs to somebody else".into())
            } else {
                match accounts::user_by_id(list.owner) {
                    Some(user) => rights_of(&user, "/".into()),
                    None => Err("the owner of the list has no account".into()),
                }
            };
            let origin = Origin {
                name: format!("{shown}, which is in {}", origin.name),
                rights,
                own: origin.own.clone(),
                alias: origin.alias.clone(),
            };
            for item in members(&list.text) {
                // A list names people. It does not lead to another list.
                if item.starts_with(b":include:") {
                    let text = format!("5.3.5 a list inside a list in {}", origin.name);
                    end(walk, Reply::ours(554, &text))?;
                } else {
                    self.member(&item, &origin, walk)?;
                }
            }
            return Ok(());
        }
        if let [kind @ (b'/' | b'|'), rest @ ..] = item {
            return match &origin.rights {
                Ok(rights) => {
                    let (what, place) = if *kind == b'/' {
                        (item, Place::File(item.to_vec(), rights.clone()))
                    } else {
                        (rest, Place::Program(rest.to_vec(), rights.clone()))
                    };
                    let recipient = Recipient {
                        called: Some([&[*kind], &rights.user.name[..], b":", what].concat()),
                        ..Recipient::new(self.qualify(&origin.alias), true)
                    };
                    walk.add(recipient, Ok(place), true);
                    Ok(())
                }
                Err(why) => {
                    let item = String::from_utf8_lossy(item);
                    end(walk, refuse(550, format!("5.7.1 {item}: {why},")))
                }
            };
        }
        let how = Recipient::new(Vec::new(), false);
        if item.starts_with(b"\\") {
            return self.follow(item, &how, walk);
        }
        let mut addresses = Vec::new();
        if message::addresses(item, &mut addresses).is_err() {
            let text = "5.1.3 a wrong address".to_string();
            return end(walk, refuse(553, text));
        }
        for address in addresses {
            self.follow(&address, &how, walk)?;
        }
        Ok(())
    }
}

impl Walk {
    /// `again` says that the queue cannot name this place. It names none that a .forward file
    /// leads to, which the user can change until then.
    fn add(&mut self, mut recipient: Recipient, place: Result<Place, Reply>, again: bool) {
        self.ends += 1;
        if (again || self.forwarded) && recipient != self.source {
            recipient.source = Some(Box::new(self.source.clone()));
        }
        self.found.add(recipient, place);
    }
}

/// The user's own rights for files and programs. Someone who may not start programs here gets
/// none of them this way either.
fn rights_of(user: &User, folder: PathBuf) -> Result<Rights, String> {
    if rights::has_shell(user) {
        return Ok(Rights {
            user: user.clone(),
            folder,
        });
    }
    let name = String::from_utf8_lossy(&user.name);
    Err(format!("{name} has no shell of /etc/shells"))
}

/// The members of a list in a file, which has comments, and one or more of them on a line.
fn members(text: &[u8]) -> Vec<Vec<u8>> {
    text.split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii)
        .filter(|line| !line.starts_with(b"#"))
        .flat_map(items)
        .collect()
}

/// What the queue calls somebody or something that has the message, or that somebody was told
/// about. No address starts as the names of files, programs, and failures do. /dev/null is
/// nobody, though it goes by the name of the alias that leads there, which can be that of a
/// mailbox too, and one that waits has no such name.
pub fn known((to, place): &Stop) -> Option<Vec<u8>> {
    match place {
        Ok(Place::Nowhere) => None,
        Err(reply) if reply.later() => None,
        _ => Some(to.told()),
    }
}

/// The same for whoever gets the message there.
pub fn person(stop: &Stop) -> Option<Vec<u8>> {
    known(stop).filter(|_| stop.1.is_ok())
}

impl Found {
    pub fn add(&mut self, recipient: Recipient, place: Result<Place, Reply>) {
        let one = (recipient, place);
        let name = known(&one);
        let same = match &name {
            Some(name) => self.names.get(name).copied(),
            None => self.stops.iter().position(|other| *other == one),
        };
        match same {
            // Whoever has a line of its own in the queue does not depend on a list.
            Some(at) if one.0.source.is_none() => self.stops[at].0.source = None,
            Some(_) => {}
            None => {
                if let Some(name) = name {
                    self.names.insert(name, self.stops.len());
                }
                self.stops.push(one);
            }
        }
    }
}

/// Where the delivery takes an address first.
#[derive(Debug, PartialEq, Eq)]
enum Lead {
    /// The alias with this name.
    Alias(Vec<u8>),
    /// The account with this name.
    Account(Vec<u8>),
    /// Another host: the name there, and its domain.
    Away((Vec<u8>, Vec<u8>)),
}

/// The alias that a name means, with its value: the name itself, or without what follows a plus
/// sign, if that alias counts.
fn alias<'a>(aliases: &'a Aliases, name: &[u8], counts: impl Fn(&[u8]) -> bool) -> Option<(Vec<u8>, &'a Vec<u8>)> {
    let key = name.to_ascii_lowercase();
    let detail = key.iter().position(|&b| b == b'+').unwrap_or(key.len());
    let known = |key: &[u8]| aliases.get(key).filter(|_| counts(key)).map(|value| (key.to_vec(), value));
    known(&key).or_else(|| known(&key[..detail]))
}

/// What the sender hears about a name that was not found. When the accounts cannot be read, as by
/// a process that has all the files open that it may, nobody knows that, and the mail waits.
fn nobody(name: &[u8], find: &dyn Fn(&[u8]) -> io::Result<Option<User>>) -> Reply {
    let open = |name: &[u8]| !matches!(find(name), Ok(None));
    match mailbox(name, &open) {
        Some(_) => Reply::ours(451, "4.3.0 The accounts cannot be read now"),
        None => Reply::ours(550, "5.1.1 User unknown"),
    }
}

fn is_account(name: &[u8]) -> bool {
    bu_sys::acl::user_id(name).is_some()
}
/// The account that a name means: the name itself, in small letters, or without what
/// follows a plus sign.
fn mailbox(name: &[u8], exists: &dyn Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
    let small = name.to_ascii_lowercase();
    let detail = name.iter().position(|&b| b == b'+');
    let names = [name, &small, &small[..detail.unwrap_or(small.len())]];
    let plain = |n: &&&[u8]| !n.is_empty() && !n.starts_with(b".") && !n.contains(&b'/');
    let found = names
        .iter()
        .filter(plain)
        .find(|n| exists(n));
    found.map(|n| n.to_vec())
}

/// A local part without the quotation marks that it does not need to be found.
pub fn unquoted(name: &[u8]) -> Vec<u8> {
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
#[cfg(test)]
fn complete(value: &[u8], host: &[u8]) -> Vec<u8> {
    rewrite(value, &mut |address, whole| (!whole).then(|| [address, b"@", host].concat()))
}

/// The value of an address field, with what this makes of each address, which hears whether the
/// address has a domain.
pub fn rewrite(value: &[u8], what: &mut dyn FnMut(&[u8], bool) -> Option<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::with_capacity(value.len());
    // Where the address begins and ends, if it turns out to be one.
    let (mut start, mut end) = (0, None);
    let (mut words, mut domain, mut angle, mut gap) = (0, false, false, false);
    let (mut quote, mut comment, mut escaped) = (None, 0, false);
    let mut finish = |out: &mut Vec<u8>, start: usize, end: &mut Option<usize>, words: usize, domain: bool| {
        if let Some(end) = end.take().filter(|_| words == 1) {
            if let Some(new) = what(&out[start..end], domain) {
                out.splice(start..end, new);
            }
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
                    finish(&mut out, start, &mut end, words, domain);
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
                    finish(&mut out, start, &mut end, words, domain);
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
            start = out.len();
            words += 1;
            gap = false;
        }
        out.push(b);
        end = Some(out.len());
    }
    if comment > 0 || angle || escaped || quote.is_some() {
        return value.to_vec();
    }
    finish(&mut out, start, &mut end, words, domain);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_waits_while_the_accounts_cannot_be_read() {
        assert_eq!(nobody(b"me+x", &|_| Ok(None)).code, 550);
        assert_eq!(nobody(b"me+x", &|_| Err(io::ErrorKind::Other.into())).code, 451);
    }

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

    /// The message would be gone, and nobody would know.
    #[test]
    fn a_list_that_names_nobody_is_an_error() {
        let list = std::env::temp_dir().join(format!("sendmail-none-{}", std::process::id()));
        fs::write(&list, "# nobody\n(nobody)\n").unwrap();
        let site = site(&format!(
            "none: (nobody)\nfew: none, root\nlist: :include:{}\n",
            list.display()
        ));
        for name in ["none", "list"] {
            let found = resolve(&site, name);
            assert_eq!(found.len(), 1, "{found:?}");
            let why = format!("554 5.3.5 the alias of {name} leads to nobody");
            assert_eq!(found[0].1, why);
        }
        fs::remove_file(list).unwrap();
        let found = resolve(&site, "few");
        assert_eq!(found[1].1, "box root", "{found:?}");
    }

    /// A program of a user that does not work must not cost that user the copy of the mailbox,
    /// and -n holds for those whom a .forward file names too.
    #[test]
    fn a_forward_file_leads_to_its_places() {
        let mut user = accounts::user_by_id(bu_sys::user_ids().1).unwrap();
        let folder = std::env::temp_dir().join(format!("sendmail-ways-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        user.home = folder.as_os_str().as_bytes().to_vec();
        let name = String::from_utf8(user.name.clone()).unwrap();
        let site = site("root: other@far.example\n");
        let look = |text: &str, plain: bool| {
            fs::write(folder.join(".forward"), text).unwrap();
            let to = |last| Recipient {
                plain,
                last,
                ..Recipient::new(site.qualify(&user.name), true)
            };
            let mut walk = Walk {
                source: to(false),
                forwarded: false,
                passed: Vec::new(),
                back: false,
                found: Found::default(),
                ends: 0,
            };
            let done = site.forward_of(&user, &to(false), &mut walk).unwrap();
            (done, walk.found.stops)
        };
        for text in ["(nobody)\n", "# nobody\n", "\n"] {
            assert_eq!(look(text, false), (false, Vec::new()), "{text}");
        }
        let (_, found) = look(&format!("\\{name}, \"|no\"\n"), false);
        let names: Vec<_> = found.iter().map(|stop| known(stop).unwrap()).collect();
        let program = format!("|{name}:no").into_bytes();
        assert_eq!(names, [site.qualify(name.as_bytes()), program.clone()]);
        // It goes by the same name when it has failed, and leads back to its user.
        let failed = (found[1].0.clone(), Err(Reply::ours(554, "5.0.0 no")));
        assert_eq!(known(&failed), Some(program));
        assert!(failed.0.source.is_some());

        let away = |found: Vec<Stop>| found[0].1 == Ok(Place::Away);
        assert!(away(look("root\n", false).1));
        assert!(!away(look("root\n", true).1));
        fs::remove_dir_all(folder).unwrap();
    }

    fn site(aliases: &str) -> Site {
        Site {
            host: b"here.example".to_vec(),
            others: vec![b"localhost".to_vec(), b"here".to_vec()],
            known: Ok(()),
            aliases: Ok(parse(aliases.as_bytes()).0),
            tables: Tables::read(&Settings::default()),
        }
    }

    fn resolve(site: &Site, address: &str) -> Vec<(String, String)> {
        let mut found = Found::default();
        site.resolve(&Recipient::new(address.into(), false), &mut found);
        found
            .stops
            .into_iter()
            .map(|(r, place)| {
                let place = match place {
                    Ok(Place::Mailbox(name)) => format!("box {}", String::from_utf8_lossy(&name)),
                    Ok(Place::Away) => "away".into(),
                    Ok(Place::Nowhere) => "nowhere".into(),
                    Ok(Place::File(path, _)) => {
                        format!("file {}", String::from_utf8_lossy(&path))
                    }
                    Ok(Place::Program(command, _)) => {
                        format!("program {}", String::from_utf8_lossy(&command))
                    }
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

    /// The name that a table leads to decides, and not the one in the address.
    #[test]
    fn a_table_can_lead_to_nobody() {
        let table = std::env::temp_dir().join(format!("sendmail-nobody-{}", std::process::id()));
        fs::write(&table, "root@here\tno-such-account\n").unwrap();
        let mut set = Settings::default();
        set.tables[1] = Some(crate::tables::Source::File(table.clone(), false));
        let mut site = site("");
        site.tables = Tables::read(&set);
        fs::remove_file(table).unwrap();
        assert_eq!(site.takes(b"root@here").unwrap_err().code, 550);
        assert!(site.takes(b"root@localhost").is_ok());
    }

    /// Two addresses are one recipient only when their mail goes to one place.
    #[test]
    fn who_is_the_same_recipient() {
        let mut site = site("staff: x@far.example\nlist+a: y@far.example\n");
        let lines = "sales@here\tann\nAnn@virt.example\tbob\nzed@here\tzed@far.example\nraw@here\t\\staff\n";
        let folder = std::env::temp_dir().join(format!("sendmail-same-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut set = Settings::default();
        fs::write(folder.join("table"), lines).unwrap();
        set.tables[1] = Some(crate::tables::Source::File(folder.join("table"), false));
        set.hosts.names = vec![b"virt.example".to_vec()];
        site.tables = Tables::read(&set);
        fs::remove_dir_all(folder).unwrap();
        let both = |name: &[u8]| [&b"Ann"[..], b"ann", b"bob", b"sales", b"staff"].contains(&name);
        let same = |site: &Site, one: &str, other: &str| {
            let same = site.same_among(one.as_bytes(), other.as_bytes(), &both);
            assert_eq!(same, site.same_among(other.as_bytes(), one.as_bytes(), &both), "{one} {other}");
            same
        };
        for (one, other, expected) in [
            // Ann and ann are two accounts, and bob is one.
            ("Ann@here", "ann@here", false),
            ("ANN@here", "ann@here", true),
            ("ANN@here", "Ann@here", false),
            ("Bob@here", "bob@HERE.example", true),
            ("\"bob\"@here", "bob", true),
            ("Ann@here", "Ann@localhost", true),
            ("Bob+x@here", "bob+X@here", true),
            ("bob+x@here", "bob@here", false),
            // An alias has no case, whoever else has the name.
            ("Staff@here", "staff@localhost", true),
            ("List+A@here", "list+a@here", true),
            // A line of the table decides.
            ("sales@here", "sales@localhost", false),
            ("Sales@here", "sales@here", true),
            ("Ann@virt.example", "Ann@here", false),
            ("ann@virt.example", "Ann@virt.example", true),
            ("zed@here", "zed@far.example", true),
            // Another host decides itself what a name is there.
            ("x@far.example", "x@FAR.example", true),
            ("X@far.example", "x@far.example", false),
            ("x@far.example", "x@here", false),
            // Nobody has one of these names.
            ("no@here", "No@here", false),
            ("no@here", "no@here.example", false),
            ("no@here", "no@HERE", true),
        ] {
            assert_eq!(same(&site, one, other), expected, "{one} {other}");
        }
        // After a backslash the alias does not count, as in the delivery.
        assert_eq!(site.lead(b"raw@here", &both).unwrap(), Ok(Lead::Account(b"staff".to_vec())));
        site.aliases = Err(Reply::ours(451, "4.3.0 no aliases"));
        assert!(same(&site, "bob@here", "bob@HERE") && !same(&site, "Bob@here", "bob@here"));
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
            let mut found = Found::default();
            let recipient = Recipient::new(address.into(), false);
            site.resolve(&recipient, &mut found);
            (recipient, found.stops)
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

    /// A name that nobody could read can be one of this host's, and its mail is not for a relay.
    #[test]
    fn mail_waits_while_the_names_of_the_host_cannot_be_read() {
        // A folder is no file with names, for root too.
        let folder = std::env::temp_dir();
        assert!(names(&folder).1.is_err_and(|reply| reply.later()));
        assert!(names(&folder.join("no such file")).1.is_ok());
        // Fw names a list that has to be there, unless it says otherwise.
        for (optional, waits) in [(true, false), (false, true)] {
            let mut settings = Settings::default();
            settings.names.names.push(b"other.example".to_vec());
            settings.names.lists.push((folder.join("no such file"), optional));
            let site = Site::read(None, &settings).unwrap();
            assert_eq!(site.known.is_err(), waits);
            assert!(site.is_own(b"Other.example"));
        }

        let mut site = site("");
        site.known = Err(Reply::ours(451, "4.3.0 no"));
        let to = |a: &str, p: &str| [(a.to_string(), p.to_string())];
        let waits = to("root@far.example", "451 4.3.0 no");
        assert_eq!(resolve(&site, "root@far.example"), waits);
        let root = to("root@here.example", "box root");
        assert_eq!(resolve(&site, "root@here.example"), root);
        assert_eq!(resolve(&site, "root"), root);
    }

    /// What is wrong with a part of an alias, and what goes to /dev/null, does not take the
    /// place of the mailbox of the same name.
    #[test]
    fn a_list_has_an_owner() {
        let site = site(
            "all: a, b\nowner-all: Keeper <keep@far.example>\nteam: c\nowner-team: d, e\n\
             logs: f\nowner-logs: /var/log/x\nplain: g\n",
        );
        let owner = |name: &[u8], direct| site.owner(&Recipient::new(name.to_vec(), direct));
        assert_eq!(owner(b"ALL+x", false).unwrap(), b"keep@far.example");
        assert_eq!(owner(b"team", false), Some(site.qualify(b"owner-team")));
        assert_eq!(owner(b"logs", false), Some(site.qualify(b"owner-logs")));
        assert_eq!([owner(b"plain", false), owner(b"owner-all", false), owner(b"all", true)], [None, None, None]);
    }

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
            [&found[0].1[..], &found[1].1[..], &found[2].1[..]],
            ["nowhere", "program cat", "box daemon"]
        );

        // Trying it again tells of the failure, and gives the mailbox no second copy.
        let mut found = Found::default();
        site.resolve(&Recipient::new(b"root".to_vec(), false), &mut found);
        let (failed, place) = found.stops.swap_remove(0);
        let mut again = Found::default();
        site.resolve(&failed, &mut again);
        assert_eq!(again.stops, [(failed, place)]);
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
        assert_eq!(
            resolve(&site, "prog"),
            [to("prog@here.example", "program cat, x")]
        );
        assert!(resolve(&site, "loop")[0]
            .1
            .starts_with("550 5.1.1 User unknown"));
        assert_eq!(
            resolve(&site, "x@far.example"),
            [to("x@far.example", "away")]
        );
    }
}
