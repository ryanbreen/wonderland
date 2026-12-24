//! What the rules mean: whom a rule covers, which commands it names, and
//! which of several rules decides.
use super::{
    defaults::{Defaults, Entry, Scope},
    Error, File,
};
use bu_bytes::Charset;
use bu_regex::Regex;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read},
    net::IpAddr,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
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
    /// An expression for the same.
    Match(Expression),
}

/// Match with the wildcards of the shell. What a rule covers does not depend on
/// the locale, which the caller chooses: `?` is a character of UTF-8, and it is
/// a byte as well. So a rule that forbids something holds in either reading.
fn like(pattern: &[u8], text: &[u8]) -> bool {
    bu_walk::matches_in(Charset::Utf8, pattern, text, false)
}

/// An extended regular expression of a rule, from its `^` to its `$`. It has the
/// same two readings.
#[derive(Clone)]
pub struct Expression {
    /// As the rule has it.
    pub text: Vec<u8>,
    readings: Rc<[Regex; 2]>,
}
impl Expression {
    /// `(?i)` behind the `^` leaves the case of letters out of it.
    pub(crate) fn new(text: Vec<u8>) -> Result<Self, String> {
        let folded = text
            .strip_prefix(b"^(?i)")
            .map(|rest| [b"^", rest].concat());
        let read = |charset| {
            let options = bu_regex::Options {
                charset,
                icase: folded.is_some(),
                ..bu_regex::Options::default()
            };
            Regex::new_bytes(folded.as_deref().unwrap_or(&text), options)
                .map_err(|e| format!("invalid regular expression: {e}"))
        };
        let readings = Rc::new([read(Charset::Utf8)?, read(Charset::Bytes)?]);
        Ok(Self { text, readings })
    }
    fn covers(&self, text: &[u8]) -> bool {
        let mut readings = self.readings.iter();
        readings.any(|regex| regex.is_match_bytes(text).unwrap_or(false))
    }
}
impl PartialEq for Expression {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
    }
}
impl Eq for Expression {}
impl std::fmt::Debug for Expression {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", String::from_utf8_lossy(&self.text))
    }
}

/// The SHA-2 digest that a command's file has to have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Digest {
    /// `sha224`, `sha256`, `sha384`, or `sha512`.
    pub name: String,
    /// The digest as the rule has it, in hexadecimal or base64.
    pub text: String,
    pub(crate) bytes: Vec<u8>,
}
impl Digest {
    /// Whether an open file has this digest. It is read from its start.
    fn covers(&self, file: &mut fs::File) -> io::Result<bool> {
        io::Seek::rewind(file)?;
        let mut hash = bu_hash::new(&self.name, None).ok_or(io::ErrorKind::Unsupported)?;
        let mut buffer = vec![0; 65536];
        loop {
            match file.read(&mut buffer) {
                Ok(0) => return Ok(hash.finish() == self.bytes),
                Ok(n) => hash.update(&buffer[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
    /// Whether an open file has one of the digests.
    pub fn any(digests: &[Self], file: &mut fs::File) -> bool {
        digests
            .iter()
            .any(|digest| digest.covers(file).unwrap_or(false))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    All,
    /// A path pattern. One that ends in a slash names each file directly in
    /// that directory.
    Path(Vec<u8>, Args),
    /// An expression for the path.
    Match(Expression, Args),
    /// Listing the rules of the target with -l and -U.
    List,
    /// A command whose file has one of these digests.
    Digest(Rc<Vec<Digest>>, Box<What>),
    /// `sudoedit` with one pattern for each file, or without any for every
    /// file.
    Edit(Option<Vec<Vec<u8>>>),
    /// `sudoedit` with an expression for the files, joined by single spaces.
    EditMatch(Expression),
    Alias(Alias<What>),
}

/// What the caller asks sudo to do.
#[derive(Debug, Clone, Copy)]
pub enum Task<'a> {
    /// Run the file with these arguments.
    Run(&'a Path, &'a [OsString]),
    /// Edit these files. The names are absolute.
    Edit(&'a [OsString]),
    /// List the target's rules.
    List,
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
    /// The tags that give a caller more than no tag at all, on or off. Their
    /// opposites give less.
    const MORE: [(Tag, bool); 5] = [
        (Tag::Setenv, true),
        (Tag::Noexec, false),
        (Tag::Passwd, false),
        (Tag::Mail, false),
        (Tag::Follow, true),
    ];
    /// Forget what gives a caller more.
    pub(crate) fn tighten(&mut self) {
        for (tag, more) in Self::MORE {
            if self.get(tag) == Some(more) {
                self.0[tag as usize] = None;
            }
        }
    }
    fn restrict(&self) -> bool {
        let mut tags = Self::MORE.iter();
        tags.any(|&(tag, more)| self.get(tag) == Some(!more))
    }
}

/// What the options of a command say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// Where the command runs, as `runcwd` has it.
    pub cwd: Option<Vec<u8>>,
    /// Seconds. 0 leaves it to the settings.
    pub timeout: Option<u32>,
    /// The seconds since 1970 from which, and until which, the rule holds.
    pub not_before: Option<i64>,
    pub not_after: Option<i64>,
}
impl Options {
    fn now(&self) -> bool {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs() as i64);
        self.not_before.is_none_or(|from| now >= from)
            && self.not_after.is_none_or(|until| now <= until)
    }
}

/// One command of a rule, with the runas list, the options, and the tags it
/// inherits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Command {
    pub runas: Option<Rc<Runas>>,
    pub options: Rc<Options>,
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
    /// The users of each broken rule behind this one, or None where that could
    /// be anybody.
    pub(crate) lost: Vec<Option<Rc<Vec<Item<Who>>>>>,
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// The Defaults entries, in order.
    pub settings: Vec<Entry>,
    pub specs: Vec<Spec>,
    /// The name of this host, which host lists are matched with.
    pub host: Vec<u8>,
    /// Whether that is only the short name, because the full one is not known.
    pub unnamed: bool,
    /// The addresses and the network masks of this host's interfaces, for
    /// host lists that have addresses. `find_networks` fills it in.
    pub networks: Vec<(IpAddr, IpAddr)>,
    /// Whether a host list has an address.
    pub addressed: bool,
    pub fold: Fold,
    /// Each alias that nothing uses. It is no error.
    pub unused: Vec<Error>,
    /// What the policy goes on without.
    pub mistakes: Vec<Error>,
    /// The files read, in order.
    pub files: Vec<File>,
}

/// Whether the case of letters does not count in the names of users and groups.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Fold {
    pub users: bool,
    pub groups: bool,
}
fn same(one: &[u8], other: &[u8], fold: bool) -> bool {
    one == other || fold && one.eq_ignore_ascii_case(other)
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
    pub tags: Tags,
    /// The digests of the command that matched, one of which its file had. They
    /// are kept from the match, because the file can change behind it.
    pub digests: Option<&'a Rc<Vec<Digest>>>,
}

impl Grant<'_> {
    pub fn needs_password(&self, defaults: &Defaults) -> bool {
        self.tag(Tag::Passwd).unwrap_or(defaults.authenticate)
    }
    fn tag(&self, tag: Tag) -> Option<bool> {
        self.tags.get(tag)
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
    /// Where the command runs, if the rule or the settings say it.
    pub fn directory<'a>(&'a self, defaults: &'a Defaults) -> Option<&'a [u8]> {
        self.command
            .options
            .cwd
            .as_ref()
            .or(defaults.runcwd.as_ref())
            .map(Vec::as_slice)
    }
    /// The seconds that the command may take, where 0 has no end.
    pub fn timeout(&self, defaults: &Defaults) -> u32 {
        let own = self.command.options.timeout.filter(|own| *own > 0);
        own.unwrap_or(defaults.command_timeout)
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
    fn covers(&self, person: &Person, fold: Fold) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Name(name) => same(name, &person.name, fold.users),
            Self::Id(uid) => *uid == person.uid,
            Self::Group(name) => person.groups.iter().any(|own| same(name, own, fold.groups)),
            Self::GroupId(gid) => person.gids.contains(gid),
            Self::Alias(alias) => return last(&alias.members, &|who| who.covers(person, fold)),
        })
    }
    /// In a runas group list a plain name or ID is a group.
    fn is_group(&self, group: (&[u8], u32), fold: Fold) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Name(own) | Self::Group(own) => same(own, group.0, fold.groups),
            Self::Id(own) | Self::GroupId(own) => *own == group.1,
            Self::Alias(alias) => return last(&alias.members, &|who| who.is_group(group, fold)),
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
    /// An alias has an answer of its own.
    fn covers(&self, policy: &Policy) -> bool {
        match self {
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
                like(&pattern.to_ascii_lowercase(), &host.to_ascii_lowercase())
            }
            Self::Alias(_) => false,
        }
    }
    /// Whether this is a full name that could be that of a host whose short name
    /// alone is known.
    fn doubtful(&self, policy: &Policy) -> bool {
        let Self::Name(pattern) = self else {
            return false;
        };
        let end = pattern.iter().position(|b| b"*?[\\.".contains(b));
        let Some(end) = end.filter(|_| policy.unnamed && pattern.contains(&b'.')) else {
            return false;
        };
        let short = &policy.host;
        let same = short
            .get(..end)
            .is_some_and(|start| start.eq_ignore_ascii_case(&pattern[..end]));
        same && (pattern[end] != b'.' || short.len() == end)
    }
}

impl Command {
    /// Whether this allows a call only in part, or under conditions.
    fn restricts(&self, digests: bool) -> bool {
        digests || self.tags.restrict() || *self.options != Options::default()
    }
    fn allows_target(&self, wish: &Wish, fold: Fold) -> bool {
        // A group the target is in anyway needs no mention in the list.
        let own = |person: &Person| wish.group.is_none_or(|(_, gid)| person.gids.contains(&gid));
        let Some(runas) = &self.runas else {
            return Some(wish.target.uid) == wish.usual && own(wish.target);
        };
        let user = if runas.users.is_empty() {
            wish.target.uid == wish.caller.uid
        } else {
            last(&runas.users, &|who| who.covers(wish.target, fold)) == Some(true)
        };
        let listed = wish
            .group
            .and_then(|group| last(&runas.groups, &|who| who.is_group(group, fold)));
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
        self.matched(task).map(|(yes, _)| yes)
    }
    /// What this says about a call, and the digests of the member that says it.
    fn matched(&self, task: Task) -> Option<(bool, Option<&Rc<Vec<Digest>>>)> {
        match self {
            Self::Digest(digests, what) => {
                let yes = what.covers(task)?;
                let Task::Run(path, _) = task else {
                    return None;
                };
                let mut file = fs::File::open(path).ok()?;
                Digest::any(digests, &mut file).then_some((yes, Some(digests)))
            }
            Self::Alias(alias) => alias.members.iter().rev().find_map(|item| {
                let (yes, digests) = item.value.matched(task)?;
                Some((yes != item.negated, digests))
            }),
            _ => self.says(task).map(|yes| (yes, None)),
        }
    }
    /// The same for a member that is neither an alias nor has a digest.
    fn says(&self, task: Task) -> Option<bool> {
        let joined = |words: &[OsString]| {
            let words: Vec<_> = words.iter().map(|word| word.as_bytes()).collect();
            words.join(&b' ')
        };
        let (named, wanted, args) = match (self, task) {
            (Self::All, _) => return Some(true),
            (Self::List, Task::List) => return Some(true),
            (Self::Edit(None), Task::Edit(_)) => return Some(true),
            (Self::Edit(Some(patterns)), Task::Edit(files)) => {
                let mut pairs = patterns.iter().zip(files);
                return hit(patterns.len() == files.len()
                    && pairs.all(|(pattern, file)| file_like(pattern, file.as_bytes())));
            }
            (Self::EditMatch(own), Task::Edit(files)) => return hit(own.covers(&joined(files))),
            (Self::Path(pattern, wanted), Task::Run(path, args)) => (
                path_like(pattern, path.as_os_str().as_bytes()),
                wanted,
                args,
            ),
            (Self::Match(own, wanted), Task::Run(path, args)) => {
                (own.covers(path.as_os_str().as_bytes()), wanted, args)
            }
            _ => return None,
        };
        hit(named
            && match wanted {
                Args::Any => true,
                Args::None => args.is_empty(),
                Args::Like(pattern) => like(pattern, &joined(args)),
                Args::Match(own) => own.covers(&joined(args)),
            })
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
                (dotted || !have.starts_with(b".")) && like(want, have)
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
            _ => like(want, have),
        })
}

impl Policy {
    /// See how names are compared, which has to be known before any is, and once
    /// more when more is known about this host.
    pub fn fold_names(&mut self) {
        let all = self.defaults(None);
        self.fold = Fold {
            users: all.case_insensitive_user,
            groups: all.case_insensitive_group,
        };
    }

    /// Whether a host list can say yes, no, and nothing about this host. With a
    /// name in doubt, more than one of these is possible.
    fn can_say(&self, hosts: &[Item<Host>]) -> [bool; 3] {
        let mut found = [false; 3];
        for item in hosts.iter().rev() {
            let [yes, no, nothing] = match &item.value {
                Host::Alias(alias) => self.can_say(&alias.members),
                host if host.doubtful(self) => [true, false, true],
                host => {
                    let yes = host.covers(self);
                    [yes, false, !yes]
                }
            };
            found[usize::from(item.negated)] |= yes;
            found[usize::from(!item.negated)] |= no;
            if !nothing {
                return found;
            }
        }
        found[2] = true;
        found
    }
    /// Whether a host list has this host, if that is not in doubt.
    fn here(&self, hosts: &[Item<Host>]) -> Option<bool> {
        match self.can_say(hosts) {
            [true, false, false] => Some(true),
            [false, ..] => Some(false),
            _ => None,
        }
    }
    /// The full names in the rules for this caller, and in the settings, that
    /// could be that of this host, which is not known.
    pub fn doubts(&self, caller: &Person) -> Vec<&[u8]> {
        fn names<'a>(policy: &Policy, hosts: &'a [Item<Host>], found: &mut Vec<&'a [u8]>) {
            for item in hosts {
                match &item.value {
                    Host::Alias(alias) => names(policy, &alias.members, found),
                    Host::Name(name) if item.value.doubtful(policy) => found.push(name),
                    _ => {}
                }
            }
        }
        let rules = self.specs.iter().filter(|spec| self.names(spec, caller));
        let settings = self.settings.iter().filter_map(|entry| match &entry.scope {
            Scope::Host(hosts) => Some(hosts),
            _ => None,
        });
        let mut found = Vec::new();
        for hosts in rules.map(|spec| &spec.hosts).chain(settings) {
            if self.here(hosts).is_none() {
                names(self, hosts, &mut found);
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
    fn names(&self, spec: &Spec, caller: &Person) -> bool {
        last(&spec.users, &|who| who.covers(caller, self.fold)) == Some(true)
    }

    /// Find the networks of this host, if a host list has an address. Without
    /// them no address matches, so whoever acts on the policy needs this first.
    pub fn find_networks(&mut self) -> io::Result<()> {
        if self.addressed {
            self.networks = bu_sys::networks()?;
        }
        Ok(())
    }

    /// The tags of a command of a rule. A broken rule for the same caller behind
    /// it could have said otherwise, so then only those that restrict count.
    pub fn tags(&self, spec: &Spec, command: &Command, caller: &Person) -> Tags {
        let covers = |users: &[Item<Who>]| last(users, &|who| who.covers(caller, self.fold));
        let mut lost = spec.lost.iter();
        let mut tags = command.tags;
        if lost.any(|users| {
            users
                .as_ref()
                .is_none_or(|users| covers(users) == Some(true))
        }) {
            tags.tighten();
        }
        tags
    }

    /// The rules for this caller on this host, in order.
    pub fn entries<'a>(&'a self, caller: &'a Person) -> impl Iterator<Item = &'a Spec> {
        self.specs
            .iter()
            .filter(|spec| self.names(spec, caller) && self.here(&spec.hosts) == Some(true))
    }
    /// Whether a rule names this caller, on whatever host.
    pub fn knows(&self, caller: &Person) -> bool {
        self.specs.iter().any(|spec| self.names(spec, caller))
    }

    /// Whether an entry holds before the command is known. Those for one user
    /// or one target need both people.
    pub fn holds(&self, entry: &Entry, people: Option<(&Person, &Person)>) -> bool {
        let covers = |list: &[Item<Who>], person: Option<&Person>| {
            person.and_then(|person| last(list, &|who| who.covers(person, self.fold)))
        };
        let answer = match &entry.scope {
            Scope::All => Some(true),
            Scope::Host(hosts) => self.here(hosts),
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

    /// Of the rules that match, the last one decides.
    pub fn decide<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Option<Grant<'a>> {
        let (grant, allowed) = self.last_match(wish, task)?;
        Some(grant).filter(|_| allowed)
    }
    /// The last rule that matches, and whether it allows the call. A rule that
    /// may not be for this host allows nothing, and what it could take from the
    /// caller is taken.
    pub fn last_match<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Option<(Grant<'a>, bool)> {
        let mut found: Option<(Grant, bool)> = None;
        for spec in self
            .specs
            .iter()
            .filter(|spec| self.names(spec, wish.caller))
        {
            let here = self.here(&spec.hosts);
            if here == Some(false) {
                continue;
            }
            for command in &spec.commands {
                if !command.allows_target(wish, self.fold) || !command.options.now() {
                    continue;
                }
                let Some((yes, digests)) = command.what.matched(task) else {
                    continue;
                };
                let allowed = yes != command.negated;
                if here.is_some() {
                    let grant = Grant {
                        spec,
                        command,
                        tags: self.tags(spec, command, wish.caller),
                        digests,
                    };
                    found = Some((grant, allowed));
                } else if let Some((before, still)) = &mut found {
                    before.tags.tighten();
                    *still &= allowed && !command.restricts(digests.is_some());
                }
            }
        }
        found
    }
}
