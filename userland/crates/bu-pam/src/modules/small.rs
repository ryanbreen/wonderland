//! The modules that answer with what they know at once.
use super::*;
use crate::engine::{CRITICAL, NOTICE, WARNING};
use bu_sys::accounts::database::User;
use std::time::Duration;

pub fn deny(call: &mut Call) -> Code {
    match call.phase {
        Phase::Authenticate | Phase::Account => Code::AuthErr,
        Phase::Establish | Phase::Delete => Code::CredErr,
        Phase::Open | Phase::Close => Code::SessionErr,
        Phase::Check | Phase::Update => Code::AuthtokErr,
    }
}

/// Yes, and without a name the user is nobody.
pub fn permit(call: &mut Call) -> Code {
    match call.user() {
        Ok(name) if name.is_empty() => call.pam.set(Item::User, Some(b"nobody")),
        Ok(_) => {}
        Err(code) => return code,
    }
    Code::Success
}

/// The answers that the arguments name.
pub fn debug(call: &mut Call) -> Code {
    let start = match call.phase {
        Phase::Authenticate => "auth=",
        Phase::Establish | Phase::Delete => "cred=",
        Phase::Account => "acct=",
        Phase::Open => "open_session=",
        Phase::Close => "close_session=",
        Phase::Check => "prechauthtok=",
        Phase::Update => "chauthtok=",
    };
    // The first one counts, if it is the name of a code.
    let word = call.args.iter().find_map(|arg| arg.strip_prefix(start.as_bytes()));
    let code = word.and_then(Code::named);
    if let Some(code) = code {
        call.talk.tell(false, format!("{start}{}", code.word()).as_bytes());
    }
    code.unwrap_or(Code::Success)
}

pub fn warn(call: &mut Call) -> Code {
    let name = match call.phase {
        Phase::Authenticate => "authenticate",
        Phase::Establish | Phase::Delete => "setcred",
        Phase::Account => "acct_mgmt",
        Phase::Open => "open_session",
        Phase::Close => "close_session",
        Phase::Check | Phase::Update => "chauthtok",
    };
    let [terminal, user, ruser, rhost] =
        [Item::Terminal, Item::User, Item::RemoteUser, Item::RemoteHost].map(|item| match call.item(item) {
            Some(_) => call.shown(item),
            None => "<unknown>".into(),
        });
    let service = call.pam.service().escape_debug().to_string();
    let bits = call.bits();
    call.log(NOTICE, &format!("function=[pam_sm_{name}] flags={bits:#x} service=[{service}] terminal=[{terminal}] \
        user=[{user}] ruser=[{ruser}] rhost=[{rhost}]").replace("flags=0x0 ", "flags=0 "));
    Code::Ignore
}

/// Yes for the caller root.
pub fn rootok(call: &mut Call) -> Code {
    if call.pam.caller() == 0 { Code::Success } else { Code::AuthErr }
}

/// nologin(5): its text for everybody, and a no for everybody but root.
pub fn nologin(call: &mut Call) -> Code {
    let own = call.value("file=").map(|file| String::from_utf8_lossy(file).into_owned());
    let files = match &own {
        Some(file) => vec![file.as_str()],
        None => vec!["/var/run/nologin", "/etc/nologin"],
    };
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    for file in files {
        match text(file) {
            Ok(None) => {}
            Ok(Some(text)) => {
                let user = account(call, &name);
                let is_root = user.as_ref().is_some_and(|user| user.uid == 0);
                if !text.is_empty() {
                    call.talk.tell(!is_root, &text);
                }
                return match user {
                    None => Code::UserUnknown,
                    Some(_) if is_root => ended(call),
                    Some(_) => Code::AuthErr,
                };
            }
            Err(error) => {
                call.log(ERROR, &why(file, &error));
                return Code::SystemErr;
            }
        }
    }
    ended(call)
}
fn ended(call: &Call) -> Code {
    if call.has("successok") { Code::Success } else { Code::Ignore }
}

/// Yes for a shell that shells(5) lists.
pub fn shells(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let shell = if user.shell.is_empty() { b"/bin/sh".to_vec() } else { user.shell };
    let file = "/etc/shells";
    match list(file) {
        Ok(text) if text.split(|&b| b == b'\n').any(|line| line == shell) => Code::Success,
        Ok(_) => Code::AuthErr,
        Err(error) => {
            call.log(ERROR, &why(file, &error));
            Code::AuthErr
        }
    }
}

/// Yes for an account of the file itself, whoever else knows accounts.
pub fn localuser(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    if name.is_empty() || name.contains(&b':') || name.contains(&b'\n') {
        call.log(NOTICE, &format!("bad user name {}", name.escape_ascii()));
        return if name.is_empty() { Code::ServiceErr } else { Code::PermDenied };
    }
    let file = String::from_utf8_lossy(call.value("file=").unwrap_or(b"/etc/passwd")).into_owned();
    match text(&file).and_then(|text| text.ok_or_else(|| io::ErrorKind::NotFound.into())) {
        Ok(text) => {
            let mut lines = text.split(|&b| b == b'\n').filter_map(|line| line.split_once_colon());
            if lines.any(|own| own == name) { Code::Success } else { Code::PermDenied }
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            Code::ServiceErr
        }
    }
}
trait Colon {
    /// What is in front of the first colon.
    fn split_once_colon(&self) -> Option<&[u8]>;
}
impl Colon for [u8] {
    fn split_once_colon(&self) -> Option<&[u8]> {
        self.iter().position(|&b| b == b':').map(|at| &self[..at])
    }
}

pub fn faildelay(call: &mut Call) -> Code {
    let time = match call.value("delay=") {
        Some(_) => match call.number("delay=") {
            Some(micros) => Some(Duration::from_micros(micros)),
            None => {
                call.log(ERROR, "delay= takes a number of microseconds");
                return Code::SystemErr;
            }
        },
        None => defined(LOGIN_DEFS, "FAIL_DELAY").and_then(|time| time.parse().ok()).map(Duration::from_secs),
    };
    // A mistake in the number must not hold a terminal for days.
    if let Some(time) = time {
        call.pam.delay(time.min(Duration::from_secs(3600)));
    }
    Code::Ignore
}

/// Yes for everybody but root, and for root on a terminal of securetty(5).
pub fn securetty(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let user = account(call, &name);
    if user.as_ref().is_some_and(|user| user.uid != 0) {
        return Code::Success;
    }
    if call.item(Item::Terminal).is_none() {
        call.log(ERROR, "the program tells no terminal");
        return Code::ServiceErr;
    }
    let no = if user.is_some() { Code::AuthErr } else { Code::UserUnknown };
    let terminal = terminal(call).to_vec();
    let file = "/etc/securetty";
    let listed = match list(file) {
        Ok(text) => text.split(|&b| b == b'\n').any(|line| !line.is_empty() && line == terminal),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Code::Success,
        Err(error) => {
            call.log(ERROR, &why(file, &error));
            return no;
        }
    };
    let console = || {
        let active = std::fs::read("/sys/class/tty/console/active").unwrap_or_default();
        let line = std::fs::read("/proc/cmdline").unwrap_or_default();
        let named = line.split(u8::is_ascii_whitespace).filter_map(|word| word.strip_prefix(b"console="));
        let mut named = named.map(|value| value.split(|&b| b == b',').next().unwrap_or_default());
        let mut active = active.split(u8::is_ascii_whitespace);
        !terminal.is_empty() && (active.any(|own| own == terminal) || named.any(|own| own == terminal))
    };
    if listed || !call.has("noconsole") && console() {
        return Code::Success;
    }
    call.log(NOTICE, &format!("root cannot log in on {}", terminal.escape_ascii()));
    no
}

/// Whether the account is one of the system, by its number.
pub fn usertype(call: &mut Call) -> Code {
    let wanted = call.args.iter().rev().find_map(|arg| match &arg[..] {
        b"issystem" => Some(true),
        b"isregular" => Some(false),
        _ => None,
    });
    let Some(wanted) = wanted else {
        call.log(CRITICAL, "neither issystem nor isregular is given");
        return Code::ServiceErr;
    };
    let user = if call.has("use_uid") { caller(call).ok_or(Code::UserUnknown) } else { user(call) };
    let user = match user {
        Ok(user) => user,
        Err(code) => return code,
    };
    let last = defined(LOGIN_DEFS, "SYS_UID_MAX").and_then(|id| id.parse().ok());
    let last = last.or_else(|| defined(LOGIN_DEFS, "UID_MIN")?.parse::<u32>().ok()?.checked_sub(1));
    // Nobody is of the system too.
    let is_system = user.uid <= last.unwrap_or(999) || user.uid == 65534;
    if is_system == wanted { Code::Success } else { Code::AuthErr }
}

/// Whether the caller is in the group wheel.
pub fn wheel(call: &mut Call) -> Code {
    let target = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    if call.has("root_only") && target.uid != 0 {
        return Code::Ignore;
    }
    let Some(caller) = caller(call) else {
        call.log(ERROR, "the caller has no account");
        return Code::ServiceErr;
    };
    let group = match call.value("group=") {
        Some(name) => database::find_group(name),
        None => database::find_group(b"wheel").and_then(|group| match group {
            None => database::find_group_by_id(0),
            found => Ok(found),
        }),
    };
    let group = match group {
        Ok(Some(group)) => group,
        Ok(None) => {
            call.log(ERROR, "there is no such group");
            return Code::AuthErr;
        }
        Err(error) => {
            call.log(ERROR, &format!("cannot look up the group: {}", bu_diag::file_error(&error)));
            return Code::AuthErr;
        }
    };
    // Who may be a member gets in neither as one nor as somebody else.
    let deny = call.has("deny");
    let is_in = member(call, &caller, &Wanted::Found(group)).unwrap_or(deny);
    let trust = if call.has("trust") { Code::Success } else { Code::Ignore };
    if is_in != deny {
        return trust;
    }
    let shown = target.name.escape_ascii();
    call.log(NOTICE, &format!("access denied to {shown} for {}", caller.name.escape_ascii()));
    Code::PermDenied
}

/// Yes or no for what a file lists.
pub fn listfile(call: &mut Call) -> Code {
    let quiet = call.has("quiet");
    let onerr = match call.value("onerr=") {
        Some(b"succeed") => Code::Success,
        Some(b"fail") | None => Code::ServiceErr,
        Some(_) => {
            call.log(ERROR, "onerr= takes succeed or fail");
            return Code::ServiceErr;
        }
    };
    let allow = match call.value("sense=") {
        Some(b"allow") => Some(true),
        Some(b"deny") => Some(false),
        _ => None,
    };
    let kind = call.value("item=").unwrap_or_default();
    let (Some(allow), Some(file)) = (allow, call.value("file=")) else {
        call.log(ERROR, "item=, sense=, and file= are needed");
        return onerr;
    };
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    if let Some(apply) = call.value("apply=").filter(|_| matches!(kind, b"tty" | b"rhost" | b"shell")) {
        let applies = match apply.strip_prefix(b"@") {
            Some(group) => named_member(call, &name, group),
            None => Some(apply == name),
        };
        match applies {
            Some(true) => {}
            Some(false) => return Code::Ignore,
            None => return Code::ServiceErr,
        }
    }
    let user = || database::user(&name);
    // What a line has to be. The original finds nothing in a list for what is not there.
    let is = |own: Option<Vec<u8>>| move |line: &[u8]| own.as_deref() == Some(line);
    let wanted: Box<dyn Fn(&[u8]) -> bool> = match kind {
        b"user" => Box::new(is(Some(name.clone()))),
        b"tty" => Box::new(is(call.item(Item::Terminal).map(|_| terminal(call).to_vec()))),
        b"rhost" => {
            // Whoever answers for the address of a host chooses the case of its name.
            let host = call.item(Item::RemoteHost).map(<[u8]>::to_vec);
            Box::new(move |line| host.as_ref().is_some_and(|host| host.eq_ignore_ascii_case(line)))
        }
        b"ruser" => Box::new(is(call.item(Item::RemoteUser).map(<[u8]>::to_vec))),
        b"group" => {
            let (call, name) = (&*call, &name);
            // What is not known counts against the user.
            Box::new(move |line| named_member(call, name, line).unwrap_or(!allow))
        }
        b"shell" => Box::new(is(user().map(|user| user.shell))),
        _ => {
            call.log(ERROR, "item= takes tty, user, rhost, ruser, group, or shell");
            return onerr;
        }
    };
    let file = String::from_utf8_lossy(file).into_owned();
    match list(&file) {
        Ok(text) => {
            let found = text.split(|&b| b == b'\n').any(|line| !line.is_empty() && wanted(line));
            if found == allow {
                return Code::Success;
            }
            if !quiet {
                call.log(ALERT, &format!("refused user {}", name.escape_ascii()));
            }
            Code::AuthErr
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if !quiet {
                call.log(ERROR, &why(&file, &error));
            }
            onerr
        }
        Err(error) => {
            call.log(ERROR, &why(&file, &error));
            // A list that somebody else may have written says yes to nobody.
            Code::AuthErr
        }
    }
}
use crate::engine::ALERT;

/// What a condition of succeed_if says of the account, or why it says nothing.
fn holds(call: &Call, user: &mut dyn FnMut() -> Option<User>, name: &[u8], [left, op, right]: [&[u8]; 3]) -> Result<bool, Code> {
    let item = |item| call.item(item).unwrap_or_default().to_vec();
    let mut of = |part: fn(User) -> Vec<u8>| user().map(part).ok_or(Code::UserUnknown);
    let value = match left {
        b"user" => name.to_vec(),
        b"uid" => of(|user| user.uid.to_string().into())?,
        b"gid" => of(|user| user.gid.to_string().into())?,
        b"shell" => of(|user| user.shell)?,
        b"home" => of(|user| user.home)?,
        b"ruser" => item(Item::RemoteUser),
        b"rhost" => item(Item::RemoteHost),
        b"tty" => item(Item::Terminal),
        b"service" => call.pam.service().into(),
        _ => return Err(Code::ServiceErr),
    };
    let numbers = || number(&value).zip(number(right)).ok_or(Code::ServiceErr);
    let matches = || bu_walk::matches(OsStr::from_bytes(right), OsStr::from_bytes(&value));
    let among = || right.split(|&b| b == b':').any(|one| one == value);
    // Nothing if it is not known: neither being in one of them nor being out of all is sure.
    let mut grouped = || {
        let user = user();
        any(right.split(|&b| b == b':').map(|group| match &user {
            Some(user) => member(call, user, &Wanted::Name(group.to_vec())),
            None => named_member(call, name, group),
        }))
    };
    Ok(match op {
        b"eq" => numbers().map(|(a, b)| a == b)?,
        b"ne" => numbers().map(|(a, b)| a != b)?,
        b"<" | b"lt" => numbers().map(|(a, b)| a < b)?,
        b"<=" | b"le" => numbers().map(|(a, b)| a <= b)?,
        b">" | b"gt" => numbers().map(|(a, b)| a > b)?,
        b">=" | b"ge" => numbers().map(|(a, b)| a >= b)?,
        b"=" => value == right,
        b"!=" => value != right,
        b"=~" => matches(),
        b"!~" => !matches(),
        b"in" => among(),
        b"notin" => !among(),
        b"ingroup" if left == b"user" => grouped() == Some(true),
        b"notingroup" if left == b"user" => grouped() == Some(false),
        // If it is not known, neither being in one nor being out of one is sure.
        b"innetgr" => in_netgroup(call, "innetgr", right, call.item(Item::RemoteHost), Some(name)) == Some(true),
        b"notinnetgr" => in_netgroup(call, "notinnetgr", right, call.item(Item::RemoteHost), Some(name)) == Some(false),
        _ => return Err(Code::ServiceErr),
    })
}
/// A number as strtol(3) reads one with any base.
fn number(text: &[u8]) -> Option<i64> {
    let text = std::str::from_utf8(text).ok()?;
    let (negative, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let lower = digits.to_ascii_lowercase();
    let (base, digits) = match lower.strip_prefix("0x") {
        Some(rest) => (16, rest),
        None if lower.len() > 1 && lower.starts_with('0') => (8, &lower[1..]),
        None => (10, &lower[..]),
    };
    if digits.starts_with(['-', '+']) {
        return None;
    }
    i64::from_str_radix(digits, base).ok().map(|value| if negative { -value } else { value })
}

pub fn succeed_if(call: &mut Call) -> Code {
    let mut words = Vec::new();
    let [mut use_uid, mut audit, mut met, mut unmet] = [false, false, true, true];
    for arg in call.args {
        match &arg[..] {
            b"debug" => {}
            b"use_uid" => use_uid = true,
            b"quiet" => (met, unmet) = (false, false),
            b"quiet_fail" => unmet = false,
            b"quiet_success" => met = false,
            b"audit" => audit = true,
            word => words.push(word),
        }
    }
    let own = if use_uid { caller(call) } else { None };
    let name = match (&own, use_uid) {
        (Some(user), _) => user.name.clone(),
        (None, true) => return Code::UserUnknown,
        (None, false) => match call.user() {
            Ok(name) => name,
            Err(code) => return code,
        },
    };
    let mut user = || own.clone().or_else(|| database::user(&name));
    for condition in words.chunks(3) {
        let shown = condition.join(&b" "[..]).escape_ascii().to_string();
        let &[left, op, right] = condition else {
            call.log(CRITICAL, &format!("incomplete condition {shown}"));
            return Code::ServiceErr;
        };
        let who = name.escape_ascii();
        match holds(call, &mut user, &name, [left, op, right]) {
            Ok(true) if met => call.log(INFO, &format!("requirement \"{shown}\" was met by user \"{who}\"")),
            Ok(true) => {}
            Ok(false) => {
                if unmet {
                    call.log(NOTICE, &format!("requirement \"{shown}\" not met by user \"{who}\""));
                }
                return Code::AuthErr;
            }
            Err(code) => {
                if code != Code::UserUnknown {
                    call.log(ERROR, &format!("cannot judge the condition {shown}"));
                } else if audit {
                    call.log(WARNING, &format!("there is no user {who}"));
                }
                return code;
            }
        }
    }
    Code::Success
}
use crate::engine::INFO;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
