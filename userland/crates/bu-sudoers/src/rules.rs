//! What the rules mean: whom a rule covers, which commands it names, and
//! which of several rules decides.
use super::{
    alias::Place,
    defaults::{Defaults, Entry, Scope},
    root::{canonical, outside},
    Error, File,
};
use bu_accounts::netgroup::Netgroups;
use bu_bytes::Charset;
use bu_regex::Regex;
use std::{
    cell::Cell,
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
    Netgroup(Vec<u8>),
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
    Netgroup(Vec<u8>),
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
    place: Place,
    readings: Rc<[Regex; 2]>,
}
impl Expression {
    /// `(?i)` behind the `^` leaves the case of letters out of it.
    pub(crate) fn new(text: Vec<u8>, place: Place) -> Result<Self, String> {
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
        Ok(Self {
            text,
            place,
            readings,
        })
    }
    /// Whether it matches. The matcher gives up after a number of steps, and that
    /// is no answer: as a "no" it would lift what the rule forbids.
    fn covers(&self, text: &[u8]) -> Result<bool, Error> {
        for regex in self.readings.iter() {
            match regex.is_match_bytes(text) {
                Ok(false) => {}
                Ok(true) => return Ok(true),
                Err(e) => return Err(self.place.error(e.to_string())),
            }
        }
        Ok(false)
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

/// The file of a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Site<'a> {
    /// The root directory that it is below, in which the paths start.
    pub root: &'a Path,
    /// Its path without symbolic links in its directory.
    pub real: &'a Path,
    /// The path that the caller typed, or that the search path gave.
    pub typed: &'a Path,
}
/// The files of a command that has another root directory in some rules.
#[derive(Debug, Clone)]
pub struct Roots<'a> {
    /// The one for a rule without CHROOT.
    pub own: Site<'a>,
    /// The one for each value of CHROOT, if there is such a file.
    pub rules: Vec<(&'a [u8], Option<Site<'a>>)>,
    /// The one that is to run, if that is known and is not `own`.
    pub chosen: Option<Site<'a>>,
}

/// What the caller asks sudo to do.
#[derive(Debug, Clone, Copy)]
pub enum Task<'a> {
    /// Run a file with these arguments. The first path has no symbolic links in
    /// its directory. The second is the one that the caller typed, or that the
    /// search path gave.
    Run(&'a Path, &'a Path, &'a [OsString]),
    /// The same with other root directories.
    RunIn(&'a Roots<'a>, &'a [OsString]),
    /// Edit these files. The names are absolute.
    Edit(&'a [OsString]),
    /// List the target's rules.
    List,
}

impl<'a> Roots<'a> {
    fn only(own: Site<'a>) -> Self {
        Self {
            own,
            rules: Vec::new(),
            chosen: None,
        }
    }
}
impl<'a> Task<'a> {
    /// The file and the arguments, for a rule without CHROOT.
    fn site(self) -> Option<(Site<'a>, &'a [OsString])> {
        match self {
            Self::Run(real, typed, args) => {
                let root = Path::new("/");
                Some((Site { root, real, typed }, args))
            }
            Self::RunIn(roots, args) => Some((roots.own, args)),
            Self::Edit(_) | Self::List => None,
        }
    }
    /// Whether the path that the caller typed is another one in some root.
    fn linked(self) -> bool {
        let own = self.site().map(|(site, _)| site);
        let more = match self {
            Self::RunIn(roots, _) => &roots.rules[..],
            _ => &[],
        };
        let mut all = own.into_iter().chain(more.iter().filter_map(|(_, site)| *site));
        all.any(|site| site.real != site.typed)
    }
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
    const MORE: [(Tag, bool); 7] = [
        (Tag::Setenv, true),
        (Tag::Noexec, false),
        (Tag::Passwd, false),
        (Tag::Mail, false),
        (Tag::Follow, true),
        (Tag::LogInput, false),
        (Tag::LogOutput, false),
    ];
    /// Forget what gives a caller more.
    pub(crate) fn tighten(&mut self) {
        for (tag, more) in Self::MORE {
            if self.get(tag) == Some(more) {
                self.0[tag as usize] = None;
            }
        }
    }
}

/// What the options of a command say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    /// The root directory of the command, as `runchroot` has it.
    pub chroot: Option<Vec<u8>>,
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
    /// Its place among the rules, from 0.
    pub(crate) place: usize,
}
/// A broken rule: how many rules were in front of it, and its users, or None where
/// that could be anybody.
pub(crate) type Lost = (usize, Option<Rc<Vec<Item<Who>>>>);

#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// The Defaults entries, in order.
    pub settings: Vec<Entry>,
    pub specs: Vec<Spec>,
    pub(crate) lost: Vec<Lost>,
    /// The name of this host, which host lists are matched with.
    pub host: Vec<u8>,
    /// Whether that is only the short name, because the full one is not known.
    pub unnamed: bool,
    /// The addresses and the network masks of this host's interfaces, for
    /// host lists that have addresses. `find_networks` fills it in.
    pub networks: Vec<(IpAddr, IpAddr)>,
    /// Whether a host list has an address.
    pub addressed: bool,
    /// Each netgroup in the policy, and what an unknown one means there.
    pub(crate) grouped: Vec<(Vec<u8>, Error)>,
    /// Who is in them, or why nobody knows. `read_netgroups` fills it in.
    pub(crate) netgroups: Netgroups,
    pub(crate) unread: Option<String>,
    /// The name of the caller, for `netgroup_tuple` in what is for nobody else.
    pub(crate) caller: Option<Vec<u8>>,
    /// How netgroups match now.
    pub(crate) matching: Cell<Matching>,
    pub fold: Fold,
    /// Each alias that nothing uses. It is no error.
    pub unused: Vec<Error>,
    /// What the policy goes on without.
    pub mistakes: Vec<Error>,
    /// The files read, in order.
    pub files: Vec<File>,
}

/// What `use_netgroups` and `netgroup_tuple` say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Matching {
    off: bool,
    /// Whether the host and the user have to be in one triple.
    both: bool,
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

/// The rule that allows a call. Where one of several can be the one, this holds
/// the call to what each of them says.
#[derive(Debug, Clone)]
pub struct Grant<'a> {
    pub spec: &'a Spec,
    pub command: &'a Command,
    pub tags: Tags,
    /// The digests of the command that matched, one of which its file had, and
    /// those of each other rule. They are kept from the match, because the file
    /// can change behind it.
    pub digests: Vec<&'a Rc<Vec<Digest>>>,
    /// The file by the name that the rule has for its directory, if it has one.
    pub path: Option<Vec<u8>>,
    /// Whether the rule is for every command, which gives SETENV too.
    whole: bool,
    chroot: Option<&'a [u8]>,
    cwd: Option<&'a [u8]>,
    /// The least TIMEOUT, and whether a rule leaves the time to the settings.
    timeout: Option<u32>,
    usual: bool,
}
/// The rule that decides a call, and whether it allows the call.
type Answer<'a> = Option<(Grant<'a>, bool)>;

/// The answer where each of two can be the right one.
fn either<'a>(one: Answer<'a>, other: Answer<'a>) -> Answer<'a> {
    match (one, other) {
        (None, None) => None,
        (Some((mut grant, _)), None) | (None, Some((mut grant, _))) => {
            grant.tags.tighten();
            Some((grant, false))
        }
        (Some((mut grant, yes)), Some((other, too))) => {
            let fits = grant.narrow(&other);
            Some((grant, yes && too && fits))
        }
    }
}

impl<'a> Grant<'a> {
    fn new(
        spec: &'a Spec,
        command: &'a Command,
        tags: Tags,
        digests: Option<&'a Rc<Vec<Digest>>>,
    ) -> Self {
        let timeout = command.options.timeout.filter(|own| *own > 0);
        Self {
            spec,
            command,
            tags,
            digests: digests.into_iter().collect(),
            path: None,
            whole: command.what == What::All,
            chroot: command.options.chroot.as_deref(),
            cwd: command.options.cwd.as_deref(),
            timeout,
            usual: timeout.is_none(),
        }
    }
    /// Hold this to what another rule says as well. The answer is false where a
    /// command cannot meet both.
    fn narrow(&mut self, other: &Self) -> bool {
        let said = |grant: &Self, tag| {
            let whole = grant.whole && tag == Tag::Setenv;
            grant.tag(tag).or(whole.then_some(true))
        };
        for (tag, more) in Tags::MORE {
            let both = [said(self, tag), said(other, tag)];
            if both[0] != both[1] {
                self.tags.0[tag as usize] = both.contains(&Some(!more)).then_some(!more);
                self.whole &= tag != Tag::Setenv;
            }
        }
        for digests in &other.digests {
            if !self.digests.contains(digests) {
                self.digests.push(digests);
            }
        }
        self.timeout = [self.timeout, other.timeout].into_iter().flatten().min();
        self.usual |= other.usual;
        // With `*` the caller chooses the directory.
        let fits = match (self.cwd, other.cwd) {
            (own, its) if own == its => true,
            (Some(b"*"), its) => {
                self.cwd = its;
                true
            }
            (_, its) => its == Some(b"*"),
        };
        fits && self.chroot == other.chroot
    }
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
    /// The streams that go into a log, in the order of `Defaults::logs`.
    pub fn logs(&self, defaults: &Defaults) -> [bool; 5] {
        let [stdin, stdout, stderr, ttyin, ttyout] = defaults.logs;
        let input = |own| self.tag(Tag::LogInput).unwrap_or(own);
        let output = |own| self.tag(Tag::LogOutput).unwrap_or(own);
        [
            input(stdin),
            output(stdout),
            output(stderr),
            input(ttyin),
            output(ttyout),
        ]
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
            .unwrap_or(defaults.setenv || self.whole)
    }
    /// The CHROOT of the rule.
    pub fn chroot(&self) -> Option<&'a [u8]> {
        self.chroot
    }
    /// Where the command runs, if the rule or the settings say it.
    pub fn directory<'b>(&'b self, defaults: &'b Defaults) -> Option<&'b [u8]> {
        self.cwd.or(defaults.runcwd.as_deref())
    }
    /// The seconds that the command may take, where 0 has no end.
    pub fn timeout(&self, defaults: &Defaults) -> u32 {
        let usual = self.usual.then_some(defaults.command_timeout);
        let all = [self.timeout, usual.filter(|usual| *usual > 0)];
        all.into_iter().flatten().min().unwrap_or(0)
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
    fn covers(&self, person: &Person, policy: &Policy) -> Option<bool> {
        let fold = policy.fold;
        hit(match self {
            Self::All => true,
            Self::Name(name) => same(name, &person.name, fold.users),
            Self::Id(uid) => *uid == person.uid,
            Self::Group(name) => person.groups.iter().any(|own| same(name, own, fold.groups)),
            Self::GroupId(gid) => person.gids.contains(gid),
            Self::Netgroup(name) => {
                let Matching { off, both } = policy.matching.get();
                let host = |host: &[u8]| !both || policy.is_host(host);
                !off && policy.netgroups.has(name, host, Some(&person.name))
            }
            Self::Alias(alias) => return last(&alias.members, &|who| who.covers(person, policy)),
        })
    }
    /// In a runas group list a plain name or ID is a group.
    fn is_group(&self, group: (&[u8], u32), fold: Fold) -> Option<bool> {
        hit(match self {
            Self::All => true,
            Self::Name(own) | Self::Group(own) => same(own, group.0, fold.groups),
            Self::Id(own) | Self::GroupId(own) => *own == group.1,
            // Only a list of users can have one.
            Self::Netgroup(_) => false,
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

/// What the full name of this host could be, where only the short one is known:
/// the names of the host lists, in lower case, that would match it.
type World = Vec<Vec<u8>>;
/// How many of them are looked at. More are more than any real policy has.
const WORLDS: usize = 4096;

/// Whether some name that starts with `short`, a host name up to its first dot
/// and with it, matches a pattern.
fn could_be(pattern: &[u8], short: &[u8]) -> bool {
    (0..=pattern.len()).any(|end| like(&pattern[..end], short))
}
/// The one such name that a pattern matches, if there is only one.
fn only(pattern: &[u8], short: &[u8]) -> Option<Vec<u8>> {
    let end = (0..=pattern.len()).find(|&end| like(&pattern[..end], short))?;
    let (start, rest) = pattern.split_at(end);
    let one = !start.contains(&b'*') && !rest.iter().any(|b| b"*?[\\".contains(b));
    one.then(|| [short, rest].concat())
}
/// Whether each name that matches `one` matches `other` too, as far as the stars
/// show it. A star in the text of `one` is then below a star of `other`.
fn within(one: &[u8], other: &[u8]) -> bool {
    let has = |pattern: &[u8], what: &[u8]| pattern.iter().any(|b| what.contains(b));
    !has(one, b"[\\") && !has(other, b"?[\\") && like(other, one)
}
/// Whether a name can match both. It cannot when they end in different text.
fn together(one: &[u8], other: &[u8]) -> bool {
    let end = |pattern: &[u8]| {
        let wild = pattern.iter().rposition(|b| b"*?[]\\".contains(b));
        wild.map_or(0, |at| at + 1)
    };
    let (one, other) = (&one[end(one)..], &other[end(other)..]);
    one.ends_with(other) || other.ends_with(one)
}

impl Host {
    /// A name without a dot is compared with the host name up to its first dot. With
    /// `netgroup_tuple`, `whose` rules these are decides too.
    fn covers(&self, policy: &Policy, world: &World, whose: Option<&Person>) -> Option<bool> {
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
                let pattern = pattern.to_ascii_lowercase();
                like(&pattern, &host.to_ascii_lowercase()) || world.contains(&pattern)
            }
            Self::Netgroup(name) => {
                let Matching { off, both } = policy.matching.get();
                let host = |own: &[u8]| {
                    policy.is_host(own) || world.contains(&own.to_ascii_lowercase())
                };
                let user = whose.map(|own| &own.name).or(policy.caller.as_ref());
                let user = user.map(Vec::as_slice).filter(|_| both);
                !off && policy.netgroups.has(name, host, user)
            }
            Self::Alias(alias) => {
                return last(&alias.members, &|host| host.covers(policy, world, whose));
            }
        })
    }
}

impl Command {
    fn allows_target(&self, wish: &Wish, policy: &Policy) -> bool {
        // A group the target is in anyway needs no mention in the list.
        let own = |person: &Person| wish.group.is_none_or(|(_, gid)| person.gids.contains(&gid));
        let Some(runas) = &self.runas else {
            return Some(wish.target.uid) == wish.usual && own(wish.target);
        };
        let user = if runas.users.is_empty() {
            wish.target.uid == wish.caller.uid
        } else {
            last(&runas.users, &|who| who.covers(wish.target, policy)) == Some(true)
        };
        let listed = wish
            .group
            .and_then(|group| last(&runas.groups, &|who| who.is_group(group, policy.fold)));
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

/// Whether the last member of a command list that matches is no exclusion, and
/// the digests of that member.
type Said<'a> = Option<(bool, Option<&'a Rc<Vec<Digest>>>)>;

fn say<'a>(list: &'a [Item<What>], task: Task, typed: bool) -> Result<Said<'a>, Error> {
    for item in list.iter().rev() {
        if let Some((yes, digests)) = item.value.matched(task, typed)? {
            return Ok(Some((yes != item.negated, digests)));
        }
    }
    Ok(None)
}

impl What {
    /// What this says about a call. With `typed`, a pattern or an expression for
    /// a path can also match the path that the caller typed.
    fn matched(&self, task: Task, typed: bool) -> Result<Said<'_>, Error> {
        match self {
            Self::Digest(digests, what) => {
                let (Some((yes, _)), Some((site, _))) = (what.matched(task, typed)?, task.site())
                else {
                    return Ok(None);
                };
                let file = canonical(site.root, site.real)
                    .and_then(|path| fs::File::open(outside(site.root, &path)));
                let has = file.is_ok_and(|mut file| Digest::any(digests, &mut file));
                Ok(has.then_some((yes, Some(digests))))
            }
            Self::Alias(alias) => say(&alias.members, task, typed),
            _ => Ok(self.covers(task, typed)?.then_some((true, None))),
        }
    }
    /// The path of the file in the words of the pattern for it, so /bin/ls for /usr/bin/ls
    /// where /bin is a link. A pattern whose directory has wildcards has no such words. In an
    /// alias, only the member that decides has any.
    fn path(&self, task: Task, typed: bool) -> Option<Vec<u8>> {
        match self {
            Self::Digest(_, what) => what.path(task, typed),
            Self::Alias(alias) => {
                let decides = |item: &&Item<Self>| {
                    item.value.matched(task, typed).is_ok_and(|said| said.is_some())
                };
                alias.members.iter().rev().find(decides)?.value.path(task, typed)
            }
            Self::Path(pattern, _) if self.covers(task, false).is_ok_and(|yes| yes) => {
                let dir = &pattern[..=pattern.iter().rposition(|&b| b == b'/')?];
                let name = task.site()?.0.real.file_name()?;
                let plain = !dir.iter().any(|b| b"*?[\\".contains(b));
                plain.then(|| [dir, name.as_bytes()].concat())
            }
            _ => None,
        }
    }
    /// The same for a member that is neither an alias nor has a digest.
    fn covers(&self, task: Task, typed: bool) -> Result<bool, Error> {
        let joined = |words: &[OsString]| {
            let words: Vec<_> = words.iter().map(|word| word.as_bytes()).collect();
            words.join(&b' ')
        };
        let site = task.site();
        let (named, wanted, args) = match (self, task) {
            (Self::All, _) | (Self::List, Task::List) | (Self::Edit(None), Task::Edit(_)) => {
                return Ok(true);
            }
            (Self::Edit(Some(patterns)), Task::Edit(files)) => {
                let mut pairs = patterns.iter().zip(files);
                return Ok(patterns.len() == files.len()
                    && pairs.all(|(pattern, file)| file_like(pattern, file.as_bytes())));
            }
            (Self::EditMatch(own), Task::Edit(files)) => return own.covers(&joined(files)),
            (Self::Path(pattern, wanted), _) => {
                let Some((site, args)) = site else {
                    return Ok(false);
                };
                let named = path_like(site.root, pattern, site.real.as_os_str().as_bytes())
                    || typed && typed_like(pattern, site.typed.as_os_str().as_bytes());
                (named, wanted, args)
            }
            (Self::Match(own, wanted), _) => {
                let Some((site, args)) = site else {
                    return Ok(false);
                };
                let named = own.covers(site.real.as_os_str().as_bytes())?
                    || typed && own.covers(site.typed.as_os_str().as_bytes())?;
                (named, wanted, args)
            }
            _ => return Ok(false),
        };
        Ok(named
            && match wanted {
                Args::Any => true,
                Args::None => args.is_empty(),
                Args::Like(pattern) => like(pattern, &joined(args)),
                Args::Match(own) => own.covers(&joined(args))?,
            })
    }
}

/// Match a path whose directory has no symbolic links left in it. Wildcards
/// do not cross a slash, and a leading dot has to be in the pattern. The
/// pattern's leading directories are resolved too, so a rule for one name of
/// a directory covers its other names.
fn path_like(root: &Path, pattern: &[u8], path: &[u8]) -> bool {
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
    let real = canonical(root, Path::new(OsStr::from_bytes(&written)));
    let mut prefix = real.map_or(written, |dir| dir.into_os_string().into_encoded_bytes());
    if !prefix.ends_with(b"/") {
        prefix.push(b'/');
    }
    let Some(rest) = path.strip_prefix(&prefix[..]) else {
        return false;
    };
    parts.drain(..fixed);
    parts.push(base);
    parts_like(&parts, rest)
}
/// Match a path as the caller typed it, where the names of directories are only
/// text.
fn typed_like(pattern: &[u8], path: &[u8]) -> bool {
    let (Some(pattern), Some(path)) = (pattern.strip_prefix(b"/"), path.strip_prefix(b"/")) else {
        return false;
    };
    let parts: Vec<_> = pattern.split(|&b| b == b'/').collect();
    parts_like(&parts, path)
}
fn parts_like(parts: &[&[u8]], path: &[u8]) -> bool {
    let rest: Vec<&[u8]> = path.split(|&b| b == b'/').collect();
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

    /// Whether a name in a netgroup is that of this host, short or as it is known.
    fn is_host(&self, name: &[u8]) -> bool {
        let short = self.host.split(|&b| b == b'.').next();
        name.eq_ignore_ascii_case(&self.host)
            || short.is_some_and(|short| name.eq_ignore_ascii_case(short))
    }

    /// The names of a host list that could be the full name of this host, which is
    /// not known.
    fn doubtful<'a>(&'a self, hosts: &'a [Item<Host>], found: &mut Vec<&'a [u8]>) {
        let short = [&self.host.to_ascii_lowercase()[..], b"."].concat();
        for item in hosts {
            match &item.value {
                Host::Alias(alias) => self.doubtful(&alias.members, found),
                Host::Netgroup(name) if self.unnamed => {
                    // These are no patterns.
                    let own = |name: &&[u8]| {
                        name.to_ascii_lowercase().starts_with(&short)
                            && !name.iter().any(|b| b"*?[\\".contains(b))
                    };
                    found.extend(self.netgroups.hosts(name).into_iter().filter(own));
                }
                Host::Name(name)
                    if self.unnamed
                        && name.contains(&b'.')
                        && could_be(&name.to_ascii_lowercase(), &short) =>
                {
                    found.push(name);
                }
                _ => {}
            }
        }
    }
    /// What this host could be, as far as these host lists tell it apart: a host
    /// that no name in doubt is for, one for each full name, and one for each
    /// set of patterns that can match a name together. The answer is nothing
    /// where that is too much to look at.
    fn worlds<'a>(&'a self, lists: impl Iterator<Item = &'a [Item<Host>]>) -> Option<Vec<World>> {
        let mut found = Vec::new();
        lists.for_each(|hosts| self.doubtful(hosts, &mut found));
        let mut names: Vec<_> = found.iter().map(|name| name.to_ascii_lowercase()).collect();
        names.sort_unstable();
        names.dedup();
        let short = [&self.host.to_ascii_lowercase()[..], b"."].concat();
        let any = [&short[..], b"*"].concat();
        let mut worlds = vec![World::new()];
        let mut sets = vec![World::new()];
        for name in &names {
            if let Some(full) = only(name, &short) {
                let own = names.iter().filter(|name| like(name, &full));
                worlds.push(own.cloned().collect());
                continue;
            }
            for at in 0..sets.len() {
                if sets[at].iter().all(|other| together(other, name)) {
                    sets.push([&sets[at][..], std::slice::from_ref(name)].concat());
                }
            }
            if sets.len() > WORLDS {
                return None;
            }
        }
        worlds.extend(sets.iter().skip(1).map(|set| {
            let follows = |name: &&Vec<u8>| {
                let mut from = set.iter().chain([&any]);
                set.contains(name) || from.any(|one| within(one, name))
            };
            names.iter().filter(follows).cloned().collect()
        }));
        Some(worlds)
    }
    fn fits(&self, hosts: &[Item<Host>], world: &World, whose: Option<&Person>) -> bool {
        last(hosts, &|host| host.covers(self, world, whose)) == Some(true)
    }
    /// Whether a host list has this host, if that is not in doubt.
    fn here(&self, hosts: &[Item<Host>], whose: Option<&Person>) -> Option<bool> {
        let worlds = self.worlds([hosts].into_iter())?;
        let mut answers = worlds.iter().map(|world| self.fits(hosts, world, whose));
        let first = answers.next()?;
        answers.all(|other| other == first).then_some(first)
    }
    /// The full names in the rules for this caller, and in the settings, that
    /// could be that of this host, which is not known.
    pub fn doubts(&self, caller: &Person) -> Vec<&[u8]> {
        let rules = self.specs.iter().filter(|spec| self.names(spec, caller));
        let settings = self.settings.iter().filter_map(|entry| match &entry.scope {
            Scope::Host(hosts) => Some(hosts),
            _ => None,
        });
        let mut found = Vec::new();
        for hosts in rules.map(|spec| &spec.hosts).chain(settings) {
            if self.here(hosts, Some(caller)).is_none() {
                self.doubtful(hosts, &mut found);
            }
        }
        found.sort_unstable();
        found.dedup();
        found
    }
    fn names(&self, spec: &Spec, caller: &Person) -> bool {
        last(&spec.users, &|who| who.covers(caller, self)) == Some(true)
    }
    /// The values of CHROOT in the rules for this caller.
    pub fn chroots(&self, caller: &Person) -> Vec<&[u8]> {
        let rules = self.specs.iter().filter(|spec| self.names(spec, caller));
        let commands = rules.flat_map(|spec| &spec.commands);
        let mut found: Vec<_> = commands
            .filter_map(|command| command.options.chroot.as_deref())
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    /// Find the networks of this host, if a host list has an address. Without
    /// them no address matches, so whoever acts on the policy needs this first.
    pub fn find_networks(&mut self) -> io::Result<()> {
        if self.addressed {
            self.networks = bu_sys::networks()?;
        }
        Ok(())
    }

    /// Find who is in the netgroups that the policy names, for a caller if there is
    /// one. Without this nobody is, so whoever acts on the policy needs it before
    /// any setting is looked at, and `settle_netgroups` behind it.
    pub fn read_netgroups(&mut self, root: &Path, caller: Option<&Person>) {
        self.caller = caller.map(|own| own.name.clone());
        if !self.grouped.is_empty() {
            match Netgroups::read(root) {
                Ok(found) => self.netgroups = found,
                Err(why) => self.unread = Some(why),
            }
        }
    }
    /// See how netgroups match for this caller, once this host is known. One that is
    /// not known is a mistake, which refuses the policy if someone could do more then.
    /// Otherwise its rule is for nobody, and counts as lost for those before it.
    pub fn settle_netgroups(&mut self, caller: Option<&Person>) -> Result<(), Vec<Error>> {
        if self.grouped.is_empty() {
            return Ok(());
        }
        let settings = self.defaults(caller.map(|own| (own, own)));
        let (used, both) = (settings.use_netgroups, settings.netgroup_tuple);
        self.matching.set(Matching { off: !used, both });
        // A user of a triple has its host only if that is known.
        let short = [&self.host.to_ascii_lowercase()[..], b"."].concat();
        let hidden = |name: &[u8]| {
            let mut hosts = self.netgroups.hosts(name).into_iter();
            hosts.any(|host| host.to_ascii_lowercase().starts_with(&short))
        };
        for (name, error) in &self.grouped {
            let shown = String::from_utf8_lossy(name);
            let why = if settings.netgroups_open || both && self.unnamed && hidden(name) {
                let host = String::from_utf8_lossy(&self.host);
                let why = format!("the full name of {host} is not known, and netgroup \"{shown}\" depends on it");
                self.mistakes.push(Error { why, kind: super::Kind::Stop, ..error.clone() });
                continue;
            } else if !used {
                if error.kind != super::Kind::Stop {
                    continue;
                }
                "netgroups are off, by the setting \"use_netgroups\"".into()
            } else if let Some(why) = &self.unread {
                why.clone()
            } else if !self.netgroups.knows(name) {
                format!("there is no netgroup \"{shown}\"")
            } else {
                continue;
            };
            self.mistakes.push(Error { why, ..error.clone() });
        }
        if self.mistakes.iter().any(|e| e.kind == super::Kind::Stop) {
            return Err(std::mem::take(&mut self.mistakes));
        }
        if used {
            self.lose_unknown();
        }
        Ok(())
    }
    /// Add each rule with an unknown netgroup to what the rules before it have lost,
    /// also to those of the same entry. If that is among the users, the rule could
    /// have been for anybody. In an alias it has refused the policy already.
    fn lose_unknown(&mut self) {
        let unknown = |list: &[Item<Who>]| {
            let mut list = list.iter();
            list.any(|who| matches!(&who.value, Who::Netgroup(name) if !self.netgroups.knows(name)))
        };
        let mut found = Vec::new();
        for spec in &self.specs {
            let mut hosts = spec.hosts.iter();
            let mut targets = spec.commands.iter().filter_map(|command| command.runas.as_ref());
            let own = if unknown(&spec.users) {
                None
            } else if hosts.any(|host| {
                matches!(&host.value, Host::Netgroup(name) if !self.netgroups.knows(name))
            }) || targets.any(|runas| unknown(&runas.users))
            {
                Some(Rc::new(spec.users.clone()))
            } else {
                continue;
            };
            found.push((spec.place, own));
        }
        self.lost.extend(found);
    }

    /// The tags of a command of a rule. A broken rule for the same caller behind
    /// it could have said otherwise, so then only those that restrict count.
    pub fn tags(&self, spec: &Spec, command: &Command, caller: &Person) -> Tags {
        let covers = |users: &[Item<Who>]| last(users, &|who| who.covers(caller, self));
        let mut behind = self.lost.iter().filter(|(place, _)| *place > spec.place);
        let mut tags = command.tags;
        // Without a tag that gives more, nobody has to be looked up.
        let mut tight = tags;
        tight.tighten();
        if tight != tags
            && behind.any(|(_, users)| {
                let mut users = users.iter();
                users.all(|users| covers(users) == Some(true))
            })
        {
            tags = tight;
        }
        tags
    }

    /// The rules for this caller on this host, in order.
    pub fn entries<'a>(&'a self, caller: &'a Person) -> impl Iterator<Item = &'a Spec> {
        self.specs
            .iter()
            .filter(|spec| self.names(spec, caller) && self.here(&spec.hosts, Some(caller)) == Some(true))
    }
    /// Whether a rule names this caller, on whatever host.
    pub fn knows(&self, caller: &Person) -> bool {
        self.specs.iter().any(|spec| self.names(spec, caller))
    }

    /// Whether an entry holds before the command is known. Those for one user
    /// or one target need both people.
    pub fn holds(&self, entry: &Entry, people: Option<(&Person, &Person)>) -> bool {
        self.may_hold(entry, people) == Some(true)
    }
    /// The same, or nothing where that is in doubt.
    fn may_hold(&self, entry: &Entry, people: Option<(&Person, &Person)>) -> Option<bool> {
        let covers = |list: &[Item<Who>], person: Option<&Person>| {
            let person = person?;
            last(list, &|who| who.covers(person, self))
        };
        let answer = match &entry.scope {
            Scope::All => Some(true),
            Scope::Host(hosts) => return self.here(hosts, people.map(|people| people.0)),
            Scope::User(users) => covers(users, people.map(|people| people.0)),
            Scope::Runas(users) => covers(users, people.map(|people| people.1)),
            Scope::Command(_) => None,
        };
        Some(answer == Some(true))
    }
    /// The settings for a caller and a target, or those for everyone.
    pub fn defaults(&self, people: Option<(&Person, &Person)>) -> Defaults {
        let settled = self.matching.take();
        let mut defaults = Defaults::default();
        for entry in &self.settings {
            defaults.take(entry, self.may_hold(entry, people));
            // As in the original, this counts for the entries behind it.
            self.matching.set(Matching {
                off: !defaults.use_netgroups,
                both: defaults.netgroup_tuple,
            });
        }
        self.matching.set(settled);
        defaults
    }
    /// Add the settings for one command, which come after all the others. They
    /// have to mean its path as the caller sees it, and as it is below its root.
    pub fn command_defaults(&self, defaults: &mut Defaults, task: Task) -> Result<(), Error> {
        let below = match task {
            Task::RunIn(Roots { chosen, .. }, args) => chosen.map(|own| (Roots::only(own), args)),
            _ => None,
        };
        let below = below.as_ref().map(|(roots, args)| Task::RunIn(roots, args));
        for entry in &self.settings {
            if let Scope::Command(list) = &entry.scope {
                let mut answers = Vec::new();
                for task in [task].into_iter().chain(below) {
                    for typed in [false, true] {
                        let said = say(list, task, typed)?;
                        answers.push(said.is_some_and(|(yes, _)| yes));
                    }
                }
                let one = answers[0];
                defaults.take(entry, answers.iter().all(|own| *own == one).then_some(one));
            }
        }
        Ok(())
    }

    /// Of the rules that match, the last one decides.
    pub fn decide<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Result<Option<Grant<'a>>, Error> {
        let answer = self.last_match(wish, task)?;
        Ok(answer
            .filter(|(_, allowed)| *allowed)
            .map(|(grant, _)| grant))
    }
    /// The last rule that matches, and whether it allows the call.
    ///
    /// Two things can leave open which rule that is: a full name of this host
    /// that is not known, and a command whose typed path and real path differ.
    /// So the policy is judged once for each host that this could be, and in each
    /// of them once by the real path and once by both paths. The call goes on
    /// only if all of them allow it, and under what each of them asks for.
    ///
    /// An error is an expression that gave no answer, and it refuses the call.
    pub fn last_match<'a>(&'a self, wish: &Wish<'a>, task: Task) -> Result<Answer<'a>, Error> {
        let mut answers = Vec::new();
        for typed in [false, true]
            .into_iter()
            .take(1 + usize::from(task.linked()))
        {
            let mut found = Vec::new();
            for spec in self.specs.iter().rev() {
                if !self.names(spec, wish.caller) {
                    continue;
                }
                let here = self.here(&spec.hosts, Some(wish.caller));
                if here == Some(false) {
                    continue;
                }
                let Some(own) = self.last_command(spec, wish, task, typed)? else {
                    continue;
                };
                found.push((spec, own));
                // Nothing in front of this one can decide.
                if here == Some(true) {
                    break;
                }
            }
            let lists = found.iter().map(|(spec, _)| &spec.hosts[..]);
            let Some(worlds) = self.worlds(lists) else {
                let grant = found.into_iter().next().map(|(_, (grant, _))| grant);
                return Ok(either(grant.map(|grant| (grant, false)), None));
            };
            answers.extend(worlds.iter().map(|world| {
                let mut found = found.iter();
                let own = found.find(|(spec, _)| self.fits(&spec.hosts, world, Some(wish.caller)));
                own.map(|(_, answer)| answer.clone())
            }));
        }
        Ok(answers.into_iter().reduce(either).flatten())
    }
    /// The last command of a rule that matches, and whether it allows the call.
    fn last_command<'a>(
        &self,
        spec: &'a Spec,
        wish: &Wish,
        task: Task,
        typed: bool,
    ) -> Result<Answer<'a>, Error> {
        for command in spec.commands.iter().rev() {
            if !command.allows_target(wish, self) || !command.options.now() {
                continue;
            }
            // Without such a file below the root of the rule, the path as it is
            // elsewhere counts, so that an exclusion holds.
            let below = match (task, &command.options.chroot) {
                (Task::RunIn(roots, args), Some(root)) => {
                    let mut rules = roots.rules.iter();
                    let site = rules.find(|(own, _)| own == root).and_then(|(_, site)| *site);
                    site.map(|site| (Roots::only(site), args))
                }
                _ => None,
            };
            let task = below
                .as_ref()
                .map_or(task, |(roots, args)| Task::RunIn(roots, args));
            if let Some((yes, digests)) = command.what.matched(task, typed)? {
                let tags = self.tags(spec, command, wish.caller);
                let mut grant = Grant::new(spec, command, tags, digests);
                grant.path = command.what.path(task, typed);
                return Ok(Some((grant, yes != command.negated)));
            }
        }
        Ok(None)
    }
}
