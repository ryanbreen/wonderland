//! The modules, each after its own manual page in Linux-PAM. Where a page leaves something
//! open, the module answers as Debian 13's did for the same call in `tests/modules.py`.
//!
//! What a module cannot find out counts against whoever wants in.
mod access;
mod authenticator;
mod exec;
mod faillock;
pub mod freebsd;
mod home;
mod namespace;
mod oath;
mod quality;
mod quota;
mod secrets;
mod small;
mod tell;
mod unix;
mod variables;
mod when;
mod xauth;
mod xdg;

pub(crate) use faillock::settle;
pub use faillock::{Attempt, Settings, Tally};
pub use secrets::replace;
pub use unix::decoy;

use crate::{
    code::Code,
    engine::{Call, Handle, Item, Phase, ERROR},
    rules, Secret,
};
use bu_accounts::netgroup::Netgroups;
use bu_sys::accounts::database::{self, Group, User};
use std::{
    cell::OnceCell,
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
};

/// How a module answers a call.
pub type Answer = fn(&mut Call) -> Code;

/// A module, by the name that rules have for it. What it has no answer for is an error of
/// the rule that asks.
pub struct Module {
    pub name: &'static str,
    pub authenticate: Option<Answer>,
    pub credentials: Option<Answer>,
    pub account: Option<Answer>,
    pub open: Option<Answer>,
    pub close: Option<Answer>,
    pub password: Option<Answer>,
}
impl Module {
    pub const fn new(name: &'static str) -> Self {
        Self { name, authenticate: None, credentials: None, account: None, open: None, close: None, password: None }
    }
    pub const fn auth(self, authenticate: Answer, credentials: Answer) -> Self {
        Self { authenticate: Some(authenticate), credentials: Some(credentials), ..self }
    }
    pub const fn account(self, account: Answer) -> Self {
        Self { account: Some(account), ..self }
    }
    pub const fn session(self, open: Answer, close: Answer) -> Self {
        Self { open: Some(open), close: Some(close), ..self }
    }
    pub const fn password(self, password: Answer) -> Self {
        Self { password: Some(password), ..self }
    }
    /// One answer for everything but the credentials.
    const fn all(self, answer: Answer, credentials: Answer) -> Self {
        self.auth(answer, credentials).account(answer).session(answer, answer).password(answer)
    }
}

fn success(_: &mut Call) -> Code {
    Code::Success
}
fn wrong(_: &mut Call) -> Code {
    Code::ServiceErr
}
fn ignore(_: &mut Call) -> Code {
    Code::Ignore
}

static MODULES: &[Module] = &[
    Module::new("pam_access.so").all(access::check, ignore),
    Module::new("pam_debug.so").all(small::debug, small::debug),
    Module::new("pam_deny.so").all(small::deny, small::deny),
    Module::new("pam_echo.so").auth(tell::echo, ignore).account(tell::echo).session(tell::echo, ignore).password(tell::echo),
    Module::new("pam_env.so").auth(ignore, variables::set).account(wrong).session(variables::set, success).password(wrong),
    Module::new("pam_exec.so").all(exec::run, ignore),
    Module::new("pam_faildelay.so").auth(small::faildelay, ignore),
    Module::new("pam_faillock.so").auth(faillock::authenticate, success).account(faillock::account),
    Module::new("pam_google_authenticator.so").auth(authenticator::authenticate, success),
    Module::new("pam_group.so").auth(ignore, when::groups),
    Module::new("pam_keyinit.so").auth(ignore, home::keyring).session(home::keyring, home::end_keyring),
    Module::new("pam_lastlog2.so").auth(ignore, ignore).account(ignore).session(tell::last_login, success),
    Module::new("pam_limits.so").session(home::limits, success),
    Module::new("pam_listfile.so").all(small::listfile, success),
    Module::new("pam_localuser.so").all(small::localuser, success),
    Module::new("pam_loginuid.so").account(home::loginuid).session(home::loginuid, success),
    Module::new("pam_mail.so").auth(ignore, tell::mail).session(tell::mail, tell::mail),
    Module::new("pam_mkhomedir.so").session(home::make, success),
    Module::new("pam_motd.so").session(tell::motd, ignore),
    Module::new("pam_namespace.so").session(namespace::open, namespace::close),
    Module::new("pam_nologin.so").auth(small::nologin, ignore).account(small::nologin),
    Module::new("pam_oath.so").auth(oath::authenticate, success),
    Module::new("pam_permit.so").auth(small::permit, success).account(success).session(success, success).password(success),
    Module::new("pam_pwhistory.so").password(unix::history),
    Module::new("pam_pwquality.so").password(quality::check),
    Module::new("pam_rootok.so").auth(small::rootok, success).account(small::rootok).password(small::rootok),
    Module::new("pam_securetty.so").auth(small::securetty, success).account(small::securetty),
    Module::new("pam_setquota.so").session(quota::set, success),
    Module::new("pam_shells.so").auth(small::shells, success).account(small::shells),
    Module::new("pam_succeed_if.so").all(small::succeed_if, ignore),
    Module::new("pam_time.so").account(when::time),
    Module::new("pam_umask.so").session(home::umask, success),
    Module::new("pam_unix.so").auth(unix::authenticate, success).account(unix::account)
        .session(unix::session, unix::session).password(unix::password),
    Module::new("pam_usertype.so").all(small::usertype, ignore),
    Module::new("pam_warn.so").all(small::warn, small::warn),
    Module::new("pam_wheel.so").auth(small::wheel, success).account(small::wheel),
    Module::new("pam_xauth.so").session(xauth::open, xauth::close),
];

/// The module of this name, if there is one.
pub fn find(name: &str) -> Option<&'static Module> {
    MODULES.iter().find(|module| module.name == name)
}
/// The names of them all.
pub fn names() -> impl Iterator<Item = &'static str> {
    MODULES.iter().map(|module| module.name)
}

/// The account of a name. A database that cannot be asked knows nobody.
fn account(call: &Call, name: &[u8]) -> Option<User> {
    database::find_user(name).unwrap_or_else(|error| {
        call.log(ERROR, &format!("cannot look up {}: {}", name.escape_ascii(), bu_diag::file_error(&error)));
        None
    })
}
/// The account of the user of the call, or the answer without one.
fn user(call: &mut Call) -> Result<User, Code> {
    let name = call.user()?;
    account(call, &name).ok_or(Code::UserUnknown)
}
/// The account of the process that runs the program.
fn caller(call: &Call) -> Option<User> {
    database::user_by_id(call.pam.caller())
}
/// A group of a rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Name(Vec<u8>),
    Number(u32),
    Found(Group),
}
/// An account, of which rules ask whether it is in a group. Its groups are looked up once.
pub(crate) struct Member<'a> {
    user: &'a User,
    groups: OnceCell<(Vec<u32>, Option<io::Error>)>,
}
impl<'a> Member<'a> {
    pub(crate) fn new(user: &'a User) -> Self {
        Self { user, groups: OnceCell::new() }
    }
    /// Whether the account is in a group. This is the one answer for every module and for the
    /// limits: the own group counts like any other, so does another name for the same number, and
    /// nobody is in a group that is not there.
    ///
    /// The error says that it is not known, because a source of groups that nsswitch.conf(5) names
    /// could not be asked. What lets somebody in, or gives them something, takes only a yes. What
    /// refuses, and a limit, holds for who may be a member too. For root the answer is always
    /// yes or no, by what could be asked, so that a directory that is down does not lock root out.
    pub(crate) fn is_in(&self, wanted: &Wanted) -> io::Result<bool> {
        let found = match wanted {
            Wanted::Name(name) => database::find_group(name),
            Wanted::Number(gid) => Ok(Some(Group { name: Vec::new(), gid: *gid, members: Vec::new() })),
            Wanted::Found(group) => Ok(Some(group.clone())),
        };
        let is_root = self.user.uid == 0;
        let group = match found {
            Ok(Some(group)) => group,
            Err(why) if !is_root => return Err(why),
            _ => return Ok(false),
        };
        let (ids, unasked) = self.groups.get_or_init(|| self.user.find_group_ids());
        let is_in = ids.contains(&group.gid) || group.members.contains(&self.user.name);
        match unasked {
            Some(why) if !is_in && !is_root => Err(io::Error::other(why.to_string())),
            _ => Ok(is_in),
        }
    }
}
/// The same for a module, with a line in the log and nothing for what is not known.
fn member(call: &Call, user: &User, wanted: &Wanted) -> Option<bool> {
    known(call, Member::new(user).is_in(wanted))
}
fn known(call: &Call, answer: io::Result<bool>) -> Option<bool> {
    answer.map_err(|why| call.log(ERROR, &format!("cannot look up the groups: {}", bu_diag::file_error(&why)))).ok()
}
/// The same for the name of a user and that of a group. Nobody is an account that is not there.
fn named_member(call: &Call, name: &[u8], group: &[u8]) -> Option<bool> {
    let wanted = Wanted::Name(group.to_vec());
    known(call, database::find_user(name).and_then(|user| user.map_or(Ok(false), |user| Member::new(&user).is_in(&wanted))))
}
/// Whether a netgroup has a triple for a host and a user, or None if that cannot be found out. One
/// that is not given matches. Nobody is in a netgroup that is not there, and the log names the `rule`.
fn in_netgroup(call: &Call, rule: &str, group: &[u8], host: Option<&[u8]>, user: Option<&[u8]>) -> Option<bool> {
    let known = Netgroups::read(Path::new("/"));
    let groups = known.map_err(|why| call.log(ERROR, &format!("cannot look up the netgroups: {why}"))).ok()?;
    let (is_in, is_damaged) = (groups.has(group, |own| host.is_none_or(|host| own.eq_ignore_ascii_case(host)), user), groups.is_damaged(group));
    let shown = group.escape_ascii();
    if is_damaged && !is_in {
        call.log_once(ERROR, &format!("{rule}: /etc/netgroup is damaged, and so it is not known who is in {shown}"));
        return None;
    }
    if !groups.knows(group) {
        call.log_once(ERROR, &format!("{rule}: there is no netgroup {shown}"));
    }
    Some(is_in)
}
/// The name of this host.
fn host_name() -> Vec<u8> {
    bu_sys::system_fields().map_or(Vec::new(), |own| own[1].as_bytes().to_vec())
}
/// Whether one of these is a yes. A no takes that all of them are known.
fn any(answers: impl IntoIterator<Item = Option<bool>>) -> Option<bool> {
    answers.into_iter().fold(Some(false), |so_far, one| match (so_far, one) {
        (Some(true), _) | (_, Some(true)) => Some(true),
        (Some(_), Some(_)) => Some(false),
        _ => None,
    })
}

/// Whose secret a module has checked, and found right. After the authentication this stays only
/// if the whole of it ended in success.
struct Shown(Vec<u8>);
pub(crate) const SHOWN: &str = "secret shown";
fn has_shown(pam: &Handle, name: &[u8]) -> bool {
    pam.kept::<Shown>(SHOWN).is_some_and(|shown| shown.0 == name)
}

/// The files of a folder whose names end with `.conf`, in their order. A folder that is not
/// there has none.
pub(crate) fn drop_ins(folder: &str) -> io::Result<Vec<PathBuf>> {
    let mut found = match std::fs::read_dir(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>()?,
    };
    found.retain(|path| path.file_name().is_some_and(|name| name.as_bytes().ends_with(b".conf")));
    found.sort();
    Ok(found)
}

/// The bytes of a file of the administrator, or nothing if it is not there.
fn text(path: &str) -> io::Result<Option<Vec<u8>>> {
    rules::bytes(Path::new(path))
}
/// The same for a list that says who gets in, which not everybody may be able to change.
fn list(path: &str) -> io::Result<Vec<u8>> {
    let file = std::fs::OpenOptions::new().read(true).custom_flags(rules::NONBLOCK).open(path)?;
    let about = file.metadata()?;
    if !about.is_file() || about.mode() & 0o002 != 0 {
        return Err(io::Error::other("either everybody can write to it, or it is not a regular file"));
    }
    rules::whole(file)
}
fn why(path: &str, error: &io::Error) -> String {
    format!("{path}: {}", bu_diag::file_error(error))
}
/// The value of a word of login.defs(5), or of another file of the kind.
fn defined(path: &str, wanted: &str) -> Option<String> {
    let text = text(path).ok()??;
    let text = String::from_utf8_lossy(&text).into_owned();
    let mut lines = text.lines().map(|line| line.split('#').next().unwrap_or_default().trim());
    lines.find_map(|line| {
        let (key, value) = line.split_once(|c: char| c == '=' || c.is_whitespace())?;
        let value = value.trim_matches(|c: char| c == '=' || c == '"' || c.is_whitespace());
        key.eq_ignore_ascii_case(wanted).then(|| value.to_owned())
    })
}
const LOGIN_DEFS: &str = "/etc/login.defs";

/// Words and numbers of a program's own time zone could move the hours of a rule, so the
/// clock is always the system's. The day counts from Monday as 0.
fn clock() -> (usize, u32) {
    let zone = bu_time::Zone::load(None).unwrap_or_else(|_| bu_time::Zone::utc());
    let shown = bu_utmp::date(&zone, bu_utmp::now(), "%u %H %M");
    let mut words = shown.split(' ').map(|word| word.parse().unwrap_or(0));
    let [day, hour, minute] = [(); 3].map(|()| words.next().unwrap_or(0u32));
    (day.saturating_sub(1) as usize % 7, hour * 60 + minute)
}

/// Ask for a new password, twice. `TYPE` stands before the word password.
fn new_password(call: &mut Call, kind: &str) -> Result<Secret, Code> {
    new_password_with(call, kind, |_, _| true)
}
/// The same, and one that `is_good` refuses does not have to be typed again.
fn new_password_with(call: &mut Call, kind: &str, mut is_good: impl FnMut(&mut Call, &Secret) -> bool) -> Result<Secret, Code> {
    let kind = match kind {
        "" => String::new(),
        kind => format!("{kind} "),
    };
    let mut answers: Vec<Secret> = Vec::new();
    for prompt in [format!("New {kind}password: "), format!("Retype new {kind}password: ")] {
        let Ok(answer) = call.talk.ask(true, prompt.as_bytes()) else {
            call.talk.tell(true, b"Password change has been aborted.");
            return Err(Code::AuthtokErr);
        };
        if answers.is_empty() && !is_good(call, &answer) {
            return Err(Code::TryAgain);
        }
        answers.push(answer);
    }
    let (second, first) = (answers.pop(), answers.pop());
    match (first, second) {
        (Some(first), Some(second)) if first.0 == second.0 => Ok(first),
        _ => {
            call.talk.tell(true, b"Sorry, passwords do not match.");
            Err(Code::TryAgain)
        }
    }
}
fn is_first_round(call: &Call) -> bool {
    call.phase == Phase::Check
}
/// The terminal, without the folder.
fn terminal<'a>(call: &'a Call) -> &'a [u8] {
    let name = call.item(Item::Terminal).unwrap_or_default();
    name.strip_prefix(b"/dev/").unwrap_or(name)
}

/// Do something with the rights of the user, and then have the own ones back.
fn as_user<T>(user: &User, what: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    use bu_sys::process::{setgroups, setresgid, setresuid};
    const SAME: u32 = u32::MAX;
    if bu_sys::user_ids().1 != 0 {
        return what();
    }
    let (groups, gid) = (bu_sys::accounts::session::groups(), bu_sys::effective_gid());
    let taken = setgroups(&user.group_ids())
        .and_then(|()| setresgid(SAME, user.gid, SAME))
        .and_then(|()| setresuid(SAME, user.uid, SAME));
    let result = taken.and_then(|()| what());
    let back = setresuid(SAME, 0, SAME).and_then(|()| setresgid(SAME, gid, SAME)).and_then(|()| setgroups(&groups));
    // What would go on with half of the rights is nobody's session.
    if back.is_err() {
        std::process::abort();
    }
    result
}
