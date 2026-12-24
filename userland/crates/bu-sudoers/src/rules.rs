//! What the rules mean: whom a rule covers, which commands it names, and
//! which of several rules decides.
use super::{
    defaults::{Defaults, Entry, Scope},
    Error, File,
};
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
};

/// A list member, which `!` turns into an exclusion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item<T> {
    pub negated: bool,
    pub value: T,
}

/// An alias, and what its definition lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias<T> {
    pub name: String,
    pub members: Rc<Vec<Item<T>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Who {
    All,
    Name(Vec<u8>),
    Id(u32),
    Group(Vec<u8>),
    GroupId(u32),
    Alias(Alias<Who>),
}

/// The machines that a rule is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Host {
    All,
    /// A pattern for the host name.
    Name(Vec<u8>),
    /// An address of an interface or of its network, or with a mask any
    /// address in a network.
    Address(IpAddr, Option<IpAddr>),
    Alias(Alias<Host>),
}

/// `(USERS:GROUPS)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Runas {
    pub users: Vec<Item<Who>>,
    pub groups: Vec<Item<Who>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Args {
    /// The rule names no arguments, so it allows any.
    Any,
    /// `""`.
    None,
    /// A pattern for the arguments, joined by single spaces.
    Like(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    All,
    /// A path pattern. One that ends in a slash names each file directly in
    /// that directory.
    Path(Vec<u8>, Args),
    /// `sudoedit` with one pattern for each file, or without any for every
    /// file.
    Edit(Option<Vec<Vec<u8>>>),
    Alias(Alias<What>),
}

/// What the caller asks sudo to do.
#[derive(Debug, Clone, Copy)]
pub enum Task<'a> {
    /// Run the file with these arguments.
    Run(&'a Path, &'a [OsString]),
    /// Edit these files. The names are absolute.
    Edit(&'a [OsString]),
}

/// The tags, in the order in which a listing shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tag {
    Setenv,
    Intercept,
    Noexec,
    Passwd,
    LogInput,
    LogOutput,
    Mail,
    Follow,
}
impl Tag {
    /// Each tag, the words that turn it on and off, and the name that `-ll`
    /// shows, if it shows one.
    pub const ALL: [(Self, &'static str, &'static str, Option<&'static str>); 8] = [
        (Self::Setenv, "SETENV", "NOSETENV", Some("setenv")),
        (
            Self::Intercept,
            "INTERCEPT",
            "NOINTERCEPT",
            Some("intercept"),
        ),
        (Self::Noexec, "NOEXEC", "EXEC", Some("noexec")),
        (Self::Passwd, "PASSWD", "NOPASSWD", Some("authenticate")),
        (
            Self::LogInput,
            "LOG_INPUT",
            "NOLOG_INPUT",
            Some("log_input"),
        ),
        (
            Self::LogOutput,
            "LOG_OUTPUT",
            "NOLOG_OUTPUT",
            Some("log_output"),
        ),
        (Self::Mail, "MAIL", "NOMAIL", None),
        (Self::Follow, "FOLLOW", "NOFOLLOW", None),
    ];
}

/// What the tags of a command say. One that no tag mentions is left to the
/// settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tags([Option<bool>; Tag::ALL.len()]);
impl Tags {
    pub fn get(&self, tag: Tag) -> Option<bool> {
        self.0[tag as usize]
    }
    pub(crate) fn set(&mut self, tag: Tag, on: bool) {
        self.0[tag as usize] = Some(on);
    }
}

/// One command of a rule, with the runas list and the tags it inherits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub runas: Option<Rc<Runas>>,
    pub tags: Tags,
    pub negated: bool,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub users: Vec<Item<Who>>,
    /// Each `:` in a rule starts another host list, and that makes a `Spec`.
    pub hosts: Vec<Item<Host>>,
    pub commands: Vec<Command>,
    pub file: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// The Defaults entries, in order.
    pub settings: Vec<Entry>,
    pub specs: Vec<Spec>,
    /// The name of this host, which host lists are matched with.
    pub host: Vec<u8>,
    /// The addresses and the network masks of this host's interfaces, for
    /// host lists that have addresses. `find_networks` fills it in.
    pub networks: Vec<(IpAddr, IpAddr)>,
    /// Whether a host list has an address.
    pub addressed: bool,
    /// Each alias that nothing uses. It is no error.
    pub unused: Vec<Error>,
    /// The files read, in order.
    pub files: Vec<File>,
}

/// An account, as rules see it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Person {
    pub name: Vec<u8>,
    pub uid: u32,
    /// The supplementary groups and the primary one.
    pub gids: Vec<u32>,
    pub groups: Vec<Vec<u8>>,
}

/// Whom the caller asks to run the command as.
#[derive(Debug, Clone, Copy)]
pub struct Wish<'a> {
    pub caller: &'a Person,
    /// The account the command gets: -u's, else the caller with -g alone, or
    /// that of `runas_default`.
    pub target: &'a Person,
    /// The user ID of `runas_default`, for rules that name no target. Without
    /// one, because no account has that name, those rules cover nobody.
    pub usual: Option<u32>,
    /// The group of -g.
    pub group: Option<(&'a [u8], u32)>,
}

/// The rule that allows a call.
#[derive(Debug, Clone, Copy)]
pub struct Grant<'a> {
    pub spec: &'a Spec,
    pub command: &'a Command,
}

impl Grant<'_> {
    pub fn needs_password(&self, defaults: &Defaults) -> bool {
        self.tag(Tag::Passwd).unwrap_or(defaults.authenticate)
    }
    fn tag(&self, tag: Tag) -> Option<bool> {
        self.command.tags.get(tag)
    }
    /// Whether the command may not run other commands.
    pub fn noexec(&self, defaults: &Defaults) -> bool {
        self.tag(Tag::Noexec).unwrap_or(defaults.noexec)
    }
    /// Take the tag for mail into the settings.
    pub fn mail(&self, defaults: &mut Defaults) {
        match self.tag(Tag::Mail) {
            Some(true) => defaults.mail_all_cmnds = true,
            Some(false) => {
                defaults.mail_always = false;
                defaults.mail_all_cmnds = false;
                defaults.mail_no_perms = false;
            }
            None => {}
        }
    }
    /// Whether sudoedit may open a file through a symbolic link.
    pub fn follow(&self, defaults: &Defaults) -> bool {
        self.tag(Tag::Follow).unwrap_or(defaults.sudoedit_follow)
    }
    /// Whether the caller may choose environment variables. An
    /// unrestricted command allows it unless a tag says otherwise.
    pub fn setenv(&self, defaults: &Defaults) -> bool {
        self.tag(Tag::Setenv)
            .unwrap_or(defaults.setenv || self.command.what == What::All)
    }
}

/// What the last matching member says, if one matches. An alias answers with
/// what its own last matching member says.
fn last<T>(items: &[Item<T>], matches: &impl Fn(&T) -> Option<bool>) -> Option<bool> {
    items
        .iter()
        .rev()
        .find_map(|item| matches(&item.value).map(|yes| yes != item.negated))
}
fn hit(matches: bool) -> Option<bool> {
    matches.then_some(true)
}

impl Who {
    fn covers(&self, person: &Person) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Name(name) => *name == person.name,
            Self::Id(uid) => *uid == person.uid,
            Self::Group(name) => person.groups.contains(name),
            Self::GroupId(gid) => person.gids.contains(gid),
            Self::Alias(alias) => return last(&alias.members, &|who| who.covers(person)),
        })
    }
    /// In a runas group list a plain name or ID is a group.
    fn is_group(&self, group: (&[u8], u32)) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Name(own) | Self::Group(own) => own == group.0,
            Self::Id(own) | Self::GroupId(own) => *own == group.1,
            Self::Alias(alias) => return last(&alias.members, &|who| who.is_group(group)),
        })
    }
}

/// The bits of an address that a mask keeps. Without a mask of the same family
/// there are none.
fn masked(address: IpAddr, mask: IpAddr) -> Option<IpAddr> {
    match (address, mask) {
        (IpAddr::V4(address), IpAddr::V4(mask)) => Some((address & mask).into()),
        (IpAddr::V6(address), IpAddr::V6(mask)) => Some((address & mask).into()),
        _ => None,
    }
}

impl Host {
    /// A name without a dot is compared with the host name up to its first dot.
    fn covers(&self, policy: &Policy) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Address(wanted, None) => {
                let mut own = policy.networks.iter();
                own.any(|(address, mask)| {
                    address == wanted || masked(*address, *mask) == Some(*wanted)
                })
            }
            Self::Address(wanted, Some(mask)) => {
                let wanted = masked(*wanted, *mask);
                let mut own = policy.networks.iter();
                own.any(|(address, _)| wanted.is_some() && masked(*address, *mask) == wanted)
            }
            Self::Name(pattern) => {
                let host = &policy.host[..];
                let short = host.split(|&b| b == b'.').next().unwrap_or_default();
                let host = if pattern.contains(&b'.') { host } else { short };
                bu_walk::matches_bytes(
                    &pattern.to_ascii_lowercase(),
                    &host.to_ascii_lowercase(),
                    false,
                )
            }
            Self::Alias(alias) => return last(&alias.members, &|own| own.covers(policy)),
        })
    }
}

impl Command {
    fn allows_target(&self, wish: &Wish) -> bool {
        // A group the target is in anyway needs no mention in the list.
        let own = |person: &Person| wish.group.is_none_or(|(_, gid)| person.gids.contains(&gid));
        let Some(runas) = &self.runas else {
            return Some(wish.target.uid) == wish.usual && own(wish.target);
        };
        let user = if runas.users.is_empty() {
            wish.target.uid == wish.caller.uid
        } else {
            last(&runas.users, &|who| who.covers(wish.target)) == Some(true)
        };
        let listed = wish
            .group
            .and_then(|group| last(&runas.groups, &|who| who.is_group(group)));
        match listed {
            // An exclusion holds even for a group of the target's.
            Some(false) => false,
            // -g alone keeps the caller's own identity, and the list has to
            // cover that too.
            Some(true) => user,
            None => user && own(wish.target),
        }
    }
}

impl What {
    fn covers(&self, task: Task) -> Option<bool> {
        let (pattern, wanted, path, args) = match (self, task) {
            (Self::All, _) => return Some(true),
            (Self::Alias(alias), _) => return last(&alias.members, &|what| what.covers(task)),
            (Self::Edit(None), Task::Edit(_)) => return Some(true),
            (Self::Edit(Some(patterns)), Task::Edit(files)) => {
                let mut pairs = patterns.iter().zip(files);
                return hit(patterns.len() == files.len()
                    && pairs.all(|(pattern, file)| file_like(pattern, file.as_bytes())));
            }
            (Self::Edit(_), Task::Run(..)) | (Self::Path(..), Task::Edit(_)) => return None,
            (Self::Path(pattern, wanted), Task::Run(path, args)) => (pattern, wanted, path, args),
        };
        let joined = || {
            let words: Vec<_> = args.iter().map(|arg| arg.as_bytes()).collect();
            words.join(&b' ')
        };
        hit(path_like(pattern, path.as_os_str().as_bytes())
            && match wanted {
                Args::Any => true,
                Args::None => args.is_empty(),
                Args::Like(pattern) => bu_walk::matches_bytes(pattern, &joined(), false),
            })
    }
    /// What this says about every command at once, if anything.
    fn everything(&self) -> Option<bool> {
        match self {
            Self::All => Some(true),
            Self::Path(..) | Self::Edit(_) => None,
            Self::Alias(alias) => last(&alias.members, &Self::everything),
        }
    }
}

/// Match a path whose directory has no symbolic links left in it. Wildcards
/// do not cross a slash, and a leading dot has to be in the pattern. The
/// pattern's leading directories are resolved too, so a rule for one name of
/// a directory covers its other names.
fn path_like(pattern: &[u8], path: &[u8]) -> bool {
    let mut parts: Vec<&[u8]> = pattern.split(|&b| b == b'/').collect();
    let Some(base) = parts.pop() else {
        return false;
    };
    let wild = |part: &[u8]| part.iter().any(|b| b"*?[\\".contains(b));
    let fixed = parts
        .iter()
        .position(|part| wild(part))
        .unwrap_or(parts.len());
    let written = [&parts[..fixed].join(&b'/')[..], b"/"].concat();
    let real = fs::canonicalize(OsStr::from_bytes(&written));
    let mut prefix = real.map_or(written, |dir| dir.into_os_string().into_encoded_bytes());
    if !prefix.ends_with(b"/") {
        prefix.push(b'/');
    }
    let Some(rest) = path.strip_prefix(&prefix[..]) else {
        return false;
    };
    let rest: Vec<&[u8]> = rest.split(|&b| b == b'/').collect();
    parts.drain(..fixed);
    parts.push(base);
    parts.len() == rest.len()
        && parts
            .iter()
            .zip(&rest)
            .enumerate()
            .all(|(i, (want, have))| {
                if want.is_empty() {
                    // Only the part behind the last slash can be empty.
                    return i + 1 == parts.len() && !have.is_empty();
                }
                let dotted = want.starts_with(b".") || want.starts_with(b"\\.");
                (dotted || !have.starts_with(b".")) && bu_walk::matches_bytes(want, have, false)
            })
}

/// Match a file that sudoedit is to open. The name counts as it was typed. A
/// wildcard covers neither a slash nor the names `.` and `..`, and no part that
/// is empty, so that a pattern does not reach another directory.
fn file_like(pattern: &[u8], file: &[u8]) -> bool {
    let parts = |text: &[u8]| text.split(|&b| b == b'/').count();
    let mut pairs = pattern
        .split(|&b| b == b'/')
        .zip(file.split(|&b| b == b'/'));
    parts(pattern) == parts(file)
        && pairs.all(|(want, have)| match have {
            b"" | b"." | b".." => want == have,
            _ => bu_walk::matches_bytes(want, have, false),
        })
}

impl Policy {
    /// Find the networks of this host, if a host list has an address. Without
    /// them no address matches, so whoever acts on the policy needs this first.
    pub fn find_networks(&mut self) -> io::Result<()> {
        if self.addressed {
            self.networks = bu_sys::networks()?;
        }
        Ok(())
    }

    /// The rules for this caller on this host, in order.
    pub fn entries<'a>(&'a self, caller: &'a Person) -> impl Iterator<Item = &'a Spec> {
        self.specs.iter().filter(|spec| {
            last(&spec.users, &|who| who.covers(caller)) == Some(true)
                && last(&spec.hosts, &|host| host.covers(self)) == Some(true)
        })
    }
    /// Whether a rule names this caller, on whatever host.
    pub fn knows(&self, caller: &Person) -> bool {
        let mut users = self.specs.iter().map(|spec| &spec.users);
        users.any(|users| last(users, &|who| who.covers(caller)) == Some(true))
    }

    /// Whether an entry holds before the command is known. Those for one user
    /// or one target need both people.
    pub fn holds(&self, entry: &Entry, people: Option<(&Person, &Person)>) -> bool {
        let covers = |list: &[Item<Who>], person: Option<&Person>| {
            person.and_then(|person| last(list, &|who| who.covers(person)))
        };
        let answer = match &entry.scope {
            Scope::All => Some(true),
            Scope::Host(hosts) => last(hosts, &|host| host.covers(self)),
            Scope::User(users) => covers(users, people.map(|people| people.0)),
            Scope::Runas(users) => covers(users, people.map(|people| people.1)),
            Scope::Command(_) => None,
        };
        answer == Some(true)
    }
    /// The settings for a caller and a target, or those for everyone.
    pub fn defaults(&self, people: Option<(&Person, &Person)>) -> Defaults {
        let mut defaults = Defaults::default();
        let entries = self.settings.iter();
        defaults.take(entries.filter(|entry| self.holds(entry, people)));
        defaults
    }
    /// Add the settings for one command, which come after all the others.
    pub fn command_defaults(&self, defaults: &mut Defaults, task: Task) {
        defaults.take(self.settings.iter().filter(|entry| match &entry.scope {
            Scope::Command(list) => last(list, &|what| what.covers(task)) == Some(true),
            _ => false,
        }));
    }

    /// Whether the last unrestricted rule for this target allows its commands.
    pub fn allows_everything(&self, wish: &Wish) -> bool {
        self.entries(wish.caller)
            .flat_map(|spec| &spec.commands)
            .filter(|command| command.allows_target(wish))
            .filter_map(|command| Some(command.what.everything()? != command.negated))
            .last()
            == Some(true)
    }

    /// Of the rules that match, the last one decides.
    pub fn decide<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Option<Grant<'a>> {
        let (grant, allowed) = self.last_match(wish, task)?;
        Some(grant).filter(|_| allowed)
    }
    /// The last rule that matches, and whether it allows the call.
    pub fn last_match<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Option<(Grant<'a>, bool)> {
        let mut found = None;
        for spec in self.entries(wish.caller) {
            for command in &spec.commands {
                if !command.allows_target(wish) {
                    continue;
                }
                if let Some(yes) = command.what.covers(task) {
                    found = Some((Grant { spec, command }, yes != command.negated));
                }
            }
        }
        found
    }
}
