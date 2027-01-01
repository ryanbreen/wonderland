//! passwd(5) and shadow(5), and the passwords that nobody may take again.
use super::*;
use crate::{
    engine::{ALERT, CRITICAL, DEBUG, INFO, NOTICE, WARNING},
    Ended,
};
use bu_accounts::{parse::PasswordAge, today, Database};
use bu_crypt::By;
use std::{fs, io::Write, path::PathBuf, time::Duration};

/// What the files say of an account. The hash goes with the memory of it.
struct Entry {
    name: String,
    uid: u32,
    /// Nothing if the account has no line in shadow(5).
    shadow: Option<Hidden>,
}
struct Hidden {
    hash: Secret,
    expired: bool,
    age: PasswordAge,
    is_early: bool,
    /// The last change is day 0, for a new password at once.
    is_reset: bool,
    notice: Option<String>,
    left: Option<u32>,
}

/// The entry of a user, or nothing if there is none. The error is that of files that
/// cannot be read whole.
fn entry(name: &[u8]) -> Result<Option<Entry>, String> {
    let files = Database::read_for_login(Path::new("/")).map_err(|why| why.lossy())?;
    let Some(account) = std::str::from_utf8(name).ok().and_then(|name| files.account(name)) else {
        return Ok(None);
    };
    let today = today();
    let shadow = files.shadow(&account.name).map(|own| {
        let age = own.password_age(today);
        let early = |(last, least): (u32, u32)| last <= today && today < last.saturating_add(least);
        Hidden {
            hash: Secret(own.fields[1].to_vec()),
            expired: own.expired(today),
            age,
            is_early: age == PasswordAge::Current && own.last_change.zip(own.minimum).is_some_and(early),
            is_reset: own.last_change == Some(0),
            notice: own.notice(today),
            left: own.last_change.zip(own.maximum).map(|(last, most)| last.saturating_add(most).saturating_sub(today)),
        }
    });
    Ok(Some(Entry { name: account.name, uid: account.uid, shadow }))
}

/// Spend the time of the password checks that a refused attempt did not make. An account's
/// hash is checked here or by the program for yescrypt, and a missing account's by nobody.
/// With both checks behind each refusal, its timing does not tell the three apart, at the
/// costs that passwd here and Debian's use.
pub fn decoy(password: &[u8], done: Option<By>) {
    // A hash of a random password that was not kept, by Debian's mkpasswd.
    const YESCRYPT: &[u8] =
        b"$y$j9T$imK9qJcijVEjL24UZNBE81$uxo7urtYxDPbXrIzaNjK4oNhUY76Oh6w2Yiwyz6w9z5";
    if done != Some(By::Own) {
        let setting = format!("$6$rounds={}$wonderlanddecoy.", bu_crypt::DEFAULT_ROUNDS);
        let _ = bu_crypt::crypt(password, &setting);
    }
    if done != Some(By::Program) {
        let _ = bu_crypt::check(YESCRYPT, password);
    }
}

/// How long a refusal takes.
const DELAY: Duration = Duration::from_secs(2);
const OPTIONS: [&str; 26] = ["debug", "audit", "quiet", "nullok", "nullresetok", "try_first_pass", "use_first_pass",
    "nodelay", "use_authtok", "authtok_type=", "nis", "remember=", "shadow", "md5", "bigcrypt", "sha256", "sha512",
    "blowfish", "gost_yescrypt", "yescrypt", "rounds=", "broken_shadow", "minlen=", "no_pass_expiry", "obscure", "nonull"];
fn options(call: &Call) {
    for arg in call.args {
        let known = |own: &&str| if own.ends_with('=') { arg.starts_with(own.as_bytes()) } else { arg == own.as_bytes() };
        if !OPTIONS.iter().any(|own| known(&own)) {
            call.log(ERROR, &format!("unrecognized option [{}]", arg.escape_ascii()));
        }
    }
}

/// The name behind the terminal or behind the session of this process, if it has one.
fn login_name() -> String {
    let id = fs::read_to_string("/proc/self/loginuid").ok().and_then(|id| id.trim().parse().ok());
    let user = id.filter(|id| *id != u32::MAX).and_then(database::user_by_id);
    user.map(|user| user.name.escape_ascii().to_string()).unwrap_or_default()
}
/// The line that programs watching the log look for.
fn log_failure(call: &Call, user: Option<&[u8]>) {
    let (real, effective) = (call.pam.caller(), bu_sys::user_ids().1);
    let shown = |item| call.shown(item);
    let mut line = format!("authentication failure; logname={} uid={real} euid={effective} tty={} ruser={} rhost={} ",
        login_name(), shown(Item::Terminal), shown(Item::RemoteUser), shown(Item::RemoteHost));
    if let Some(user) = user {
        line += &format!(" user={}", user.escape_ascii());
    }
    call.log(NOTICE, &line);
}

/// The user has shown the password of this module, or needs none, which its account rules want
/// to know.
struct Proven;
const PROVEN: &str = "unix proven";
/// The refusals since the last password that was right, of which the third is the last.
const REFUSED: &str = "unix refused";

pub fn authenticate(call: &mut Call) -> Code {
    options(call);
    check(call)
}
/// The same, whatever options there are.
pub(super) fn check(call: &mut Call) -> Code {
    call.pam.drop_kept(PROVEN);
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    if name.starts_with(b"-") || name.starts_with(b"+") {
        call.log(NOTICE, &format!("bad username [{}]", name.escape_ascii()));
        return Code::UserUnknown;
    }
    let found = entry(&name);
    if let Ok(Some(Entry { shadow: Some(own), .. })) = &found {
        let without = call.has("nullok") || call.has("nullresetok") && own.is_reset;
        if own.hash.0.is_empty() && without && !call.flags.no_empty {
            call.pam.keep(PROVEN, Proven);
            return Code::Success;
        }
    }
    if call.pam.token.is_none() {
        let answer = if call.has("use_first_pass") {
            None
        } else {
            let asked = call.talk.ask(true, b"Password: ");
            if let Err(Ended) = asked {
                call.log(CRITICAL, "conversation failed");
            }
            asked.ok()
        };
        let Some(answer) = answer else {
            call.log(CRITICAL, &format!("auth could not identify password for [{}]", name.escape_ascii()));
            return if call.has("use_first_pass") { Code::AuthErr } else { Code::AuthtokErr };
        };
        call.pam.token = Some(answer);
    }
    if !call.has("nodelay") {
        call.pam.delay(DELAY);
    }
    let password = call.pam.token.as_ref().map_or(&[][..], |token| &token.0);
    let (own, no) = match &found {
        Ok(Some(Entry { shadow: Some(own), .. })) => (Some(&own.hash.0), Code::AuthErr),
        Ok(Some(_)) => (None, Code::AuthinfoUnavail),
        Ok(None) => (None, Code::UserUnknown),
        Err(_) => (None, Code::AuthinfoUnavail),
    };
    // No password opens an account without one, not even an empty one.
    let checked = own.filter(|hash| !hash.is_empty()).map(|hash| bu_crypt::check(hash, password));
    if checked.as_ref().is_some_and(|checked| checked.matches) {
        call.pam.drop_kept(REFUSED);
        call.pam.keep(PROVEN, Proven);
        call.pam.keep(SHOWN, Shown(name));
        return Code::Success;
    }
    decoy(password, checked.as_ref().and_then(|checked| checked.by));
    if let Err(error) = &found {
        call.log(CRITICAL, error);
    }
    if checked.is_some_and(|checked| checked.lacks) {
        call.log(CRITICAL, bu_crypt::LACKING);
    }
    if matches!(found, Ok(None)) {
        call.log(WARNING, "check pass; user unknown");
        // It may be a password that was typed at the wrong prompt.
        log_failure(call, None);
    } else {
        log_failure(call, Some(&name));
    }
    let count = call.pam.kept::<u32>(REFUSED).map_or(1, |count| count + 1);
    call.pam.keep(REFUSED, count);
    if count < 3 { no } else { Code::MaxTries }
}

const EXPIRED: &str = "Your account has expired; please contact your system administrator.";

pub fn account(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let shown = name.escape_ascii().to_string();
    let own = match entry(&name) {
        Ok(Some(Entry { shadow: Some(own), .. })) => own,
        Ok(Some(_)) => {
            call.log(ERROR, &format!("there is no line for {shown} in the file of the passwords"));
            return if call.has("broken_shadow") { Code::Success } else { Code::AuthinfoUnavail };
        }
        Ok(None) => {
            call.log(ALERT, &format!("could not identify user (from getpwnam({shown}))"));
            return Code::UserUnknown;
        }
        Err(error) => {
            call.log(ERROR, &error);
            return if call.has("broken_shadow") { Code::Success } else { Code::AuthinfoUnavail };
        }
    };
    if own.expired {
        call.log(NOTICE, &format!("account {shown} has expired (account expired)"));
        call.complain(EXPIRED.as_bytes());
        return Code::AcctExpired;
    }
    // Somebody who came in another way, as with a key, has no use for a new password.
    let other_way = call.has("no_pass_expiry") && call.pam.kept::<Proven>(PROVEN).is_none();
    match own.age {
        PasswordAge::Inactive if !other_way => {
            call.log(NOTICE, &format!("account {shown} has expired (failed to change password)"));
            call.complain(EXPIRED.as_bytes());
            Code::AuthtokExpired
        }
        PasswordAge::ChangeRequired if !other_way => {
            let why = if own.is_reset { "root enforced" } else { "password aged" };
            call.log(NOTICE, &format!("expired password for user {shown} ({why})"));
            call.complain(own.notice.unwrap_or_default().as_bytes());
            Code::NewAuthtokReqd
        }
        PasswordAge::Current => {
            if let Some(notice) = own.notice {
                let left = own.left.unwrap_or_default();
                call.log(DEBUG, &format!("password for user {shown} will expire in {left} days"));
                call.say(notice.as_bytes());
            }
            Code::Success
        }
        _ => Code::Success,
    }
}

pub fn session(call: &mut Call) -> Code {
    options(call);
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    if name.is_empty() {
        call.log(CRITICAL, "open_session - error recovering username");
        return Code::SessionErr;
    }
    if call.has("quiet") {
        return Code::Success;
    }
    let shown = name.escape_ascii();
    if call.phase == Phase::Close {
        call.log(INFO, &format!("session closed for user {shown}"));
        return Code::Success;
    }
    let uid = database::user(&name).map_or("getpwnam error".into(), |user| user.uid.to_string());
    let by = login_name();
    call.log(INFO, &format!("session opened for user {shown}(uid={uid}) by {by}(uid={})", call.pam.caller()));
    Code::Success
}

/// The longest new password.
const LONGEST: usize = 511;

/// The hash of a new password, by the method of the arguments. A method that is too weak
/// for a new password gives way to that of our passwd.
fn hashed(call: &Call, password: &[u8]) -> Result<String, &'static str> {
    let rounds = call.number("rounds=").and_then(|n| u32::try_from(n).ok());
    let sha = |id: u8| {
        let rounds = rounds.map_or_else(bu_shadow::sha_rounds, |rounds| rounds.clamp(1000, 999_999_999));
        bu_crypt::hash(password, &format!("${id}$rounds={rounds}${}", bu_crypt::salt()?))
    };
    // It is what FreeBSD's passwd takes without a setting, and its crypt(3) has no yescrypt.
    if call.has("sha512") || cfg!(target_os = "freebsd") {
        return sha(6);
    }
    if call.has("sha256") {
        return sha(5);
    }
    if call.has("blowfish") && password.len() <= 72 {
        let salt = bu_crypt::salt()? + &bu_crypt::salt()?;
        // The last of 22 characters has only two bits.
        let last = [".", "O", "e", "u"][usize::from(salt.as_bytes()[31]) % 4];
        let cost = rounds.map_or(10, |rounds| rounds.clamp(4, 31));
        return bu_crypt::hash(password, &format!("$2b${cost:02}${}{last}", &salt[..21]));
    }
    if bu_crypt::has_yescrypt() && password.len() <= bu_crypt::LONGEST_YESCRYPT {
        return bu_crypt::yescrypt(password, rounds.map_or_else(bu_shadow::yescrypt_cost, |cost| cost.clamp(1, 11)));
    }
    sha(6)
}

pub fn password(call: &mut Call) -> Code {
    if is_first_round(call) {
        options(call);
    }
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let shown = name.escape_ascii().to_string();
    let own = match entry(&name) {
        Ok(Some(own)) => own,
        Ok(None) => {
            call.log(DEBUG, &format!("user \"{shown}\" does not exist in /etc/passwd"));
            return Code::UserUnknown;
        }
        Err(error) => {
            call.log(ERROR, &error);
            return Code::AuthinfoUnavail;
        }
    };
    let by_root = call.pam.caller() == 0;
    // Root knows no old password, and needs none, but for one that has just run out at a login. FreeBSD
    // does not ask for that one again, which let the user in a moment ago.
    let knows = !by_root || call.flags.expired_only && !call.pam.is_freebsd;
    if is_first_round(call) {
        return if knows { old_password(call, &own) } else { Code::Success };
    }
    let old = call.pam.old_token.take();
    let least = call.number("minlen=").map_or(6, |least| least as usize);
    let kind = String::from_utf8_lossy(call.value("authtok_type=").unwrap_or_default()).into_owned();
    let mut hash = None;
    for _ in 0..3 {
        let given = call.pam.token.is_some();
        if !given {
            if call.has("use_authtok") || call.has("use_first_pass") {
                break;
            }
            match new_password(call, &kind) {
                Ok(new) => call.pam.token = Some(new),
                Err(Code::TryAgain) => return Code::TryAgain,
                Err(_) => break,
            }
        }
        let new = call.pam.token.as_ref().map_or(&[][..], |token| &token.0);
        let wrong = if new.is_empty() {
            "No password has been supplied."
        } else if new.len() > LONGEST || new.contains(&0) {
            "You must choose a shorter password."
        } else if !by_root && old.as_ref().is_some_and(|old| old.0 == new) {
            "The password has not been changed."
        } else if !by_root && new.len() < least {
            "You must choose a longer password."
        } else if !by_root && call.number("remember=").is_some() && is_past(call, PAST, &own, new) {
            "Password has been already used. Choose another."
        } else {
            hash = Some(hashed(call, new));
            break;
        };
        call.pam.token = None;
        call.complain(wrong.as_bytes());
        if given {
            break;
        }
    }
    call.pam.old_token = old;
    let hash = match hash {
        Some(Ok(hash)) => hash,
        Some(Err(error)) => {
            call.log(CRITICAL, error);
            return Code::AuthtokErr;
        }
        None => return Code::AuthtokErr,
    };
    let old = own.shadow.as_ref().map(|own| &own.hash.0[..]);
    if let Some(count) = call.number("remember=") {
        let kept = remember(Path::new(PAST), &own.name, own.uid, old.unwrap_or_default(), count as usize);
        if let Err(error) = kept {
            call.log(ERROR, &why(PAST, &error));
            return Code::AuthtokErr;
        }
    }
    match bu_shadow::store_hash(&own.name, old, &hash) {
        Ok(()) => {
            call.log(NOTICE, &format!("password changed for {shown}"));
            Code::Success
        }
        Err(error) => {
            call.log(CRITICAL, &error.lossy());
            Code::AuthtokErr
        }
    }
}

/// Have the owner of the account show that they are the one.
fn old_password(call: &mut Call, own: &Entry) -> Code {
    let hash = own.shadow.as_ref().map_or(&b"*"[..], |own| &own.hash.0);
    if !hash.is_empty() {
        if !call.has("nodelay") {
            call.pam.delay(DELAY);
        }
        if call.pam.old_token.is_none() {
            call.say(format!("Changing password for {}.", own.name).as_bytes());
            match call.talk.ask(true, b"Current password: ") {
                Ok(answer) => call.pam.old_token = Some(answer),
                Err(Ended) => {
                    call.log(NOTICE, "password - (old) token not obtained");
                    return Code::AuthtokRecoverErr;
                }
            }
        }
        let old = call.pam.old_token.as_ref().map_or(&[][..], |old| &old.0);
        let checked = bu_crypt::check(hash, old);
        if !checked.matches {
            decoy(old, checked.by);
            call.pam.old_token = None;
            log_failure(call, Some(own.name.as_bytes()));
            return if own.shadow.is_some() { Code::AuthErr } else { Code::AuthinfoUnavail };
        }
    }
    let Some(own) = &own.shadow else {
        return Code::AuthinfoUnavail;
    };
    if own.expired {
        return Code::AcctExpired;
    }
    if own.age == PasswordAge::Inactive {
        return Code::AuthtokExpired;
    }
    if own.is_early && call.pam.caller() != 0 {
        call.complain(b"You must wait longer to change your password.");
        return Code::AuthtokErr;
    }
    Code::Success
}

/// The hashes of earlier passwords, one line for each user: the name, the number of the user,
/// how many there are, and the hashes with commas between them, of which the last is the newest.
const PAST: &str = "/etc/security/opasswd";

fn past(path: &Path, user: &str) -> io::Result<Vec<Secret>> {
    let Some(text) = rules::bytes(path)? else {
        return Ok(Vec::new());
    };
    let text = Secret(text);
    let mut lines = text.0.split(|&b| b == b'\n').map(|line| line.splitn(4, |&b| b == b':').collect::<Vec<_>>());
    let line = lines.find(|line| line[0] == user.as_bytes());
    let hashes = line.and_then(|line| line.get(3).copied()).unwrap_or_default();
    Ok(hashes.split(|&b| b == b',').filter(|hash| !hash.is_empty()).map(|hash| Secret(hash.to_vec())).collect())
}
/// Add the hash of the password that goes, and keep the newest `count`.
fn remember(path: &Path, user: &str, uid: u32, hash: &[u8], count: usize) -> io::Result<()> {
    if count == 0 || hash.is_empty() || !bu_crypt::is_hash(hash) {
        return Ok(());
    }
    let _lock = bu_accounts::Lock::acquire(Path::new("/")).map_err(io::Error::other)?;
    let mut all = past(path, user)?;
    if all.last().is_none_or(|last| last.0 != hash) {
        all.push(Secret(hash.to_vec()));
    }
    let start = all.len().saturating_sub(count.min(400));
    let mut out = Secret(Vec::new());
    let old = Secret(rules::bytes(path)?.unwrap_or_default());
    // Room for all of it at once leaves no copy behind.
    out.0.reserve_exact(old.0.len() + 1024 + all.iter().map(|hash| hash.0.len() + 1).sum::<usize>());
    for line in old.0.split_inclusive(|&b| b == b'\n') {
        if line.split(|&b| b == b':').next() != Some(user.as_bytes()) {
            out.0.extend_from_slice(line);
        }
    }
    if out.0.last().is_some_and(|&last| last != b'\n') {
        out.0.push(b'\n');
    }
    write!(out.0, "{user}:{uid}:{}:", all.len() - start)?;
    for (at, hash) in all[start..].iter().enumerate() {
        out.0.extend_from_slice(if at == 0 { b"" } else { b"," });
        out.0.extend_from_slice(&hash.0);
    }
    out.0.push(b'\n');
    replaced(path, &out.0)
}
/// Put a file in the place of another in one step, for root alone.
fn replaced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty()).unwrap_or(Path::new("/"));
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".{}", std::process::id()));
    let new: PathBuf = folder.join(name);
    let write = || {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&new, path)?;
        fs::File::open(folder)?.sync_all()
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(&new);
    }
    result
}

/// pam_pwhistory(8), whose arguments count more than pwhistory.conf(5).
pub fn history(call: &mut Call) -> Code {
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let own = match entry(&name) {
        Ok(Some(own)) => own,
        Ok(None) => return Code::UserUnknown,
        Err(error) => {
            call.log(ERROR, &error);
            return Code::AuthtokErr;
        }
    };
    let conf = String::from_utf8_lossy(call.value("conf=").unwrap_or(b"/etc/security/pwhistory.conf")).into_owned();
    let settings = match faillock::settings(&conf) {
        Ok(None) if call.value("conf=").is_some() => {
            call.log(ERROR, &why(&conf, &io::ErrorKind::NotFound.into()));
            return Code::AuthtokErr;
        }
        Ok(found) => found.unwrap_or_default(),
        Err(error) => {
            call.log(ERROR, &why(&conf, &error));
            return Code::AuthtokErr;
        }
    };
    let set = |key: &str| settings.iter().rev().find(|(own, _)| own == key).map(|(_, value)| value.clone());
    let value = |key: &str| {
        let given = call.value(&format!("{key}=")).map(|value| String::from_utf8_lossy(value).into_owned());
        given.or_else(|| set(key))
    };
    // A word that is no number is 0, as there. The next module then has no new password.
    let number = |key: &str, usual: usize| value(key).map_or(usual, |value| value.parse().unwrap_or(0));
    let (count, tries) = (number("remember", 10), number("retry", 1).max(1));
    let file = value("file").unwrap_or(PAST.into());
    let kind = value("authtok_type").unwrap_or_default();
    let enforced = call.pam.caller() != 0 || call.has("enforce_for_root") || set("enforce_for_root").is_some();
    if count == 0 || is_first_round(call) {
        return if count == 0 { Code::Ignore } else { Code::Success };
    }
    let old = own.shadow.as_ref().map_or(&[][..], |own| &own.hash.0);
    if let Err(error) = remember(Path::new(&file), &own.name, own.uid, old, count) {
        call.log(ERROR, &why(&file, &error));
        return Code::AuthtokErr;
    }
    for _ in 0..tries {
        if call.pam.token.is_none() {
            if call.has("use_authtok") {
                return Code::AuthtokErr;
            }
            match new_password(call, &kind) {
                Ok(new) => call.pam.token = Some(new),
                Err(Code::TryAgain) => continue,
                Err(code) => return code,
            }
        }
        let new = call.pam.token.take().unwrap_or(Secret(Vec::new()));
        if new.0.is_empty() {
            call.complain(b"No password has been supplied.");
            return Code::AuthtokErr;
        }
        if is_past(call, &file, &own, &new.0) {
            if enforced {
                call.complain(b"Password has been already used. Choose another.");
                continue;
            }
            call.say(b"Password has been already used.");
        }
        call.pam.token = Some(new);
        return Code::Success;
    }
    Code::MaxTries
}
/// Whether a new password is one that the file has.
fn is_past(call: &Call, file: &str, own: &Entry, new: &[u8]) -> bool {
    match past(Path::new(file), &own.name) {
        Ok(all) => all.iter().any(|hash| bu_crypt::check(&hash.0, new).matches),
        Err(error) => {
            call.log(ERROR, &why(file, &error));
            true
        }
    }
}
