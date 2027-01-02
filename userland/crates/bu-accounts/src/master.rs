//! The accounts of FreeBSD, which are in one file for root, /etc/master.passwd.
//! master.passwd(5) gives each line ten fields: the name, the password, the user and
//! group IDs, the login class, the time when the password has to be changed, the time
//! when the account ends, the comment, the home, and the shell. The system's own
//! programs read databases that pwd_mkdb(8) makes of it, with a passwd(5) for everybody.
//!
//! The account commands know passwd(5) and shadow(5). `view` gives them both, made of
//! that file, and `merge` puts what they changed into it. A line that a command leaves
//! alone stays as it is, to the byte. What the file has no field for is refused.
//!
//! The two times are seconds, and shadow(5) has days. A time to come is the day after
//! it began, so that nothing ends early, and one that is past is a day that is past.
//!
//! `*LOCKED*` before a password is the lock that pw(8) sets. It stops each kind of
//! login, also one with a key, where `!` in shadow(5) stops only the password. An
//! edit sees it as `!`, and a login as an account that has expired.
use crate::{parse, Result};
use crate::shown_path;
use bu_messages::{raw, reason, text, Message};
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const NAME: &str = "master.passwd";
pub const MODE: u32 = 0o600;
/// The lock of pw(8).
const LOCKED: &[u8] = b"*LOCKED*";
const DAY: u64 = 86400;
/// shadow(5): from this number of days on, a password has no greatest age.
const FOREVER: u32 = 99999;

/// Whether the accounts of the tree are in master.passwd: on FreeBSD those of the
/// system always are, and those of another tree if it has the file.
pub fn used(root: &Path) -> bool {
    let place = |path: &Path| fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    cfg!(target_os = "freebsd")
        && (fs::symlink_metadata(root.join("etc").join(NAME)).is_ok() || place(root) == place(Path::new("/")))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}
/// One time for all that this process edits, so that a line does not change between
/// two looks at it.
fn edited() -> u64 {
    static START: OnceLock<u64> = OnceLock::new();
    *START.get_or_init(now)
}

/// A line of the file.
struct Entry<'a> {
    fields: [&'a [u8]; 10],
    change: u64,
    expire: u64,
}
impl<'a> Entry<'a> {
    fn parse(line: &'a [u8]) -> Option<Self> {
        let mut fields = [&[][..]; 10];
        let mut parts = line.split(|b| *b == b':');
        for field in &mut fields {
            *field = parts.next()?;
        }
        // Without a number there is no end.
        let time = |text: &[u8]| match text {
            b"" => Some(0),
            _ if !text.iter().all(u8::is_ascii_digit) => None,
            _ => std::str::from_utf8(text).ok()?.parse().ok(),
        };
        let (change, expire) = (time(fields[5])?, time(fields[6])?);
        let whole = parts.next().is_none() && !line.iter().any(u8::is_ascii_control);
        let known = parse::known_name(fields[0]) && parse::id(fields[2]).is_some() && parse::id(fields[3]).is_some();
        (whole && known).then_some(Self { fields, change, expire })
    }
    /// The line of passwd(5).
    fn public(&self) -> Vec<u8> {
        let [name, _, uid, gid, _, _, _, comment, home, shell] = self.fields;
        [name, b"x", uid, gid, comment, home, shell].join(&b':')
    }
    /// The nine fields of shadow(5).
    fn secret(&self, now: u64) -> Vec<Vec<u8>> {
        let mut row = vec![Vec::new(); 9];
        row[0] = self.fields[0].to_vec();
        row[1] = match self.fields[1].strip_prefix(LOCKED) {
            Some(rest) => [b"!", rest].concat(),
            None => self.fields[1].to_vec(),
        };
        match day(self.change, now) {
            None => {}
            Some(0) => row[2] = b"0".to_vec(),
            // Nobody knows when the password was set, only when it is due.
            Some(due) => (row[2], row[4]) = (b"1".to_vec(), (due - 1).to_string().into_bytes()),
        }
        row[7] = day(self.expire, now).map(|day| day.to_string().into_bytes()).unwrap_or_default();
        row
    }
    fn locked(&self) -> bool {
        self.fields[1].starts_with(LOCKED)
    }
}
/// The day from which on a time is past.
fn day(time: u64, now: u64) -> Option<u32> {
    let day = if time <= now { time / DAY } else { time.div_ceil(DAY) };
    (time != 0).then(|| u32::try_from(day).unwrap_or(u32::MAX - 1))
}

fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|b| *b == b'\n').map(|line| line.strip_suffix(b"\n").unwrap_or(line))
}
fn name_of(line: &[u8]) -> &[u8] {
    line.split(|b| *b == b':').next().unwrap_or_default()
}

/// The file as passwd(5) and shadow(5), for an edit. A line that is no record is in the
/// first, as it is.
fn view(master: &[u8], now: u64) -> [Vec<u8>; 2] {
    let [mut public, mut secret] = [Vec::new(), Vec::new()];
    for line in lines(master) {
        match Entry::parse(line) {
            Some(entry) => {
                public.extend(entry.public());
                secret.extend(entry.secret(now).join(&b':'));
                secret.push(b'\n');
            }
            None => public.extend(line),
        }
        public.push(b'\n');
    }
    [public, secret]
}
/// The two for a login. A line that is no record keeps its name alone, which then has no
/// account. `warning` gives the days before the change of a password in which a login of
/// the class says so.
pub(crate) fn login_view(master: &[u8], now: u64, warning: &dyn Fn(&[u8]) -> Option<u32>) -> [Vec<u8>; 2] {
    let [mut public, mut secret] = [Vec::new(), Vec::new()];
    for line in lines(master) {
        let Some(entry) = Entry::parse(line) else {
            public.extend([name_of(line), b":\n"].concat());
            continue;
        };
        public.extend(entry.public());
        public.push(b'\n');
        let mut row = entry.secret(now);
        if entry.locked() {
            row[7] = b"1".to_vec();
        }
        if entry.change > now {
            row[5] = warning(entry.fields[4]).map(|days| days.to_string().into_bytes()).unwrap_or_default();
        }
        secret.extend(row.join(&b':'));
        secret.push(b'\n');
    }
    [public, secret]
}

fn number(field: &[u8]) -> Option<u32> {
    parse::id(field)
}
fn no_place(what: &'static str, name: &[u8]) -> Message {
    text!("%s has no place for %s, and '%s' stays as it was", NAME, what, login(name))
}
/// The name of an account in the file.
fn login(name: &[u8]) -> Message {
    // As the originals write one. The databases take none with a control character.
    raw(&*String::from_utf8_lossy(name))
}

/// The old name of an account, and its new one.
pub type Rename = (Vec<u8>, Vec<u8>);

/// The new file, made of the new passwd(5) and shadow(5). A line is that of the account
/// with its name, wherever the line is now, or with the name that `renames` says it had.
/// `lifetime` is how long a new password of a login class lasts, if that is limited.
fn merge(
    master: &[u8],
    [public, secret]: [&[u8]; 2],
    renames: &[Rename],
    now: u64,
    lifetime: &dyn Fn(&[u8]) -> Option<u64>,
) -> Result<Vec<u8>> {
    let old: Vec<_> = lines(master).map(|line| (line, Entry::parse(line))).collect();
    let mut own: HashMap<&[u8], Vec<usize>> = HashMap::new();
    for (at, (_, entry)) in old.iter().enumerate().rev() {
        if let Some(entry) = entry {
            own.entry(entry.fields[0]).or_default().push(at);
        }
    }
    let mut secrets: HashMap<&[u8], Vec<Vec<&[u8]>>> = HashMap::new();
    let rows: Vec<Vec<&[u8]>> = lines(secret).map(|line| line.split(|b| *b == b':').collect()).collect();
    for row in rows.into_iter().rev() {
        secrets.entry(row[0]).or_default().push(row);
    }
    let mut out = Vec::new();
    for line in lines(public) {
        let fields: Vec<_> = line.split(|b| *b == b':').collect();
        let [name, field, uid, gid, comment, home, shell] = fields[..] else {
            // It was no record before, and an edit adds none.
            out.extend(line);
            out.push(b'\n');
            continue;
        };
        let row = secrets.get_mut(name).and_then(Vec::pop);
        let row = row.filter(|row| row.len() == 9);
        let mut row = row.ok_or_else(|| text!("'%s' has no password entry", login(name)))?;
        if field != b"x" {
            // As in passwd(5), a password there counts before the other.
            row[1] = field;
        }
        let known_as = renames.iter().find(|(_, new)| new == name).map_or(name, |(old, _)| old);
        let before = own.get_mut(known_as).and_then(Vec::pop);
        let before = before.and_then(|at| old[at].1.as_ref());
        let known = before.map(|entry| entry.secret(now));
        let same = |n: usize| known.as_ref().is_some_and(|known| known[n] == row[n]);
        let kept = |n: usize| before.map_or(Vec::new(), |entry| entry.fields[n].to_vec());

        let password = match (row[1].strip_prefix(b"!"), before) {
            _ if same(1) => kept(1),
            // A new account without a password, which is not locked for keys.
            (Some(b"" | b"!" | b"*"), None) => b"*".to_vec(),
            (Some(rest), _) => [LOCKED, rest].concat(),
            _ => row[1].to_vec(),
        };
        let class = kept(4);
        let expire = match number(row[7]) {
            _ if same(7) => kept(6),
            None => b"0".to_vec(),
            Some(day) => (u64::from(day) * DAY).max(1).to_string().into_bytes(),
        };
        let last = number(row[2]);
        let today = (now / DAY) as u32;
        let fresh = !same(1) && last == Some(today);
        let greatest = number(row[4]).filter(|days| *days < FOREVER && !(fresh && same(4)));
        let untouched = [2, 3, 4, 5, 6].iter().all(|n| same(*n));
        let change = if untouched {
            kept(5)
        } else {
            let given = |n: usize| !row[n].is_empty() && !same(n);
            if given(3) && number(row[3]) != Some(0) {
                return Err(no_place("the least age of a password", name));
            }
            if given(6) {
                return Err(no_place("the days after which an old password is of no use", name));
            }
            if given(5) && before.is_some() {
                return Err(no_place("the days of a warning, which login.conf(5) has for a class", name));
            }
            let time = match (last, greatest) {
                (Some(0), _) => 1,
                (Some(last), Some(days)) => u64::from(last.saturating_add(days)) * DAY,
                (None, Some(_)) => {
                    return Err(no_place("the greatest age of a password without the day of its last change", name));
                }
                (Some(last), None) if last != today => {
                    return Err(no_place("the day of the last change of a password", name));
                }
                (Some(_), None) if fresh && !row[1].starts_with(b"!") => {
                    lifetime(&class).map_or(0, |seconds| now.saturating_add(seconds))
                }
                _ => 0,
            };
            time.to_string().into_bytes()
        };
        let time = |field: Vec<u8>| if field.is_empty() && before.is_none() { b"0".to_vec() } else { field };
        let (change, expire) = (time(change), time(expire));
        let fields: [&[u8]; 10] = [name, &password, uid, gid, &class, &change, &expire, comment, home, shell];
        out.extend(fields.join(&b':'));
        out.push(b'\n');
    }
    Ok(out)
}

/// What is wrong with a file that somebody wrote by hand: a line that is no record and was
/// not there before, a name with two lines, or no account with the user ID 0 . The line itself may have a hash, so only its number is told.
pub fn looks_wrong(old: &[u8], new: &[u8]) -> Option<String> {
    if !new.ends_with(b"\n") {
        return Some(format!("incomplete {NAME} file"));
    }
    let known: HashSet<_> = lines(old).collect();
    let (mut names, mut root) = (HashSet::new(), false);
    for (at, line) in lines(new).enumerate() {
        let Some(entry) = Entry::parse(line) else {
            let comment = line.trim_ascii_start();
            if comment.is_empty() || comment.starts_with(b"#") || known.contains(line) {
                continue;
            }
            return Some(format!("invalid {NAME} entry on line {}", at + 1));
        };
        if !names.insert(entry.fields[0]) {
            return Some(format!("a second {NAME} entry of '{}'", String::from_utf8_lossy(entry.fields[0])));
        }
        root |= parse::id(entry.fields[2]) == Some(0);
    }
    (!root).then(|| "no account has the user ID 0".into())
}

/// A new line of group(5), which has no gshadow(5) beside it here: a field that says that
/// the password is there becomes one that no password matches.
fn public_group(new: &[u8], old: &[u8]) -> Vec<u8> {
    let known: HashSet<_> = lines(old).collect();
    let mut out = Vec::new();
    for line in lines(new) {
        let mut fields: Vec<_> = line.split(|b| *b == b':').collect();
        if !known.contains(line) && fields.len() == 4 && matches!(fields[1], b"x" | b"!" | b"") {
            fields[1] = b"*";
        }
        out.extend(fields.join(&b':'));
        out.push(b'\n');
    }
    out
}

/// passwd(5) or shadow(5) of a tree whose accounts are in master.passwd.
pub(crate) fn part(root: &Path, name: &str) -> Result<Option<Vec<u8>>> {
    let master = crate::journal::read(root, NAME, MODE)?.ok_or_else(|| text!("missing %s", NAME))?;
    let [public, secret] = view(&master, edited());
    Ok(match name {
        "passwd" => Some(public),
        "shadow" => Some(secret),
        _ => None,
    })
}

/// A database, its mode, its new bytes, and its present bytes.
pub type Change = (&'static str, u32, Vec<u8>, Vec<u8>);
/// What to write for a set of changes. On FreeBSD, those of passwd(5) and shadow(5) are
/// one of master.passwd.
pub fn changes(root: &Path, writes: &[Change], renames: &[Rename]) -> Result<Vec<Change>> {
    if !used(root) {
        return Ok(writes.to_vec());
    }
    if writes.iter().any(|write| write.0 == "gshadow") {
        return Err("a group of FreeBSD has no administrators and no password of its own".into());
    }
    let mut all: Vec<_> = writes.iter().filter(|write| write.0 == NAME).cloned().collect();
    let new = |name: &str| writes.iter().find(|write| write.0 == name);
    if new("passwd").is_some() || new("shadow").is_some() {
        let master = crate::journal::read(root, NAME, MODE)?.ok_or_else(|| text!("missing %s", NAME))?;
        let now = view(&master, edited());
        let [public, secret] = ["passwd", "shadow"].map(new);
        let parts = [(public, &now[0]), (secret, &now[1])];
        if parts.iter().any(|(write, now)| write.is_some_and(|write| write.3 != **now)) {
            return Err("account database changed".into());
        }
        let [public, secret] = parts.map(|(write, now)| write.map_or(now, |write| &write.2));
        let lifetime = |class: &[u8]| bu_sys::accounts::class::seconds(class, "passwordtime");
        let merged = merge(&master, [public, secret], renames, edited(), &lifetime)?;
        all.push((NAME, MODE, merged, master));
    }
    for (name, mode, new, old) in writes {
        match *name {
            "passwd" | "shadow" | NAME => {}
            "group" => all.push((*name, *mode, public_group(new, old), old.clone())),
            _ => all.push((*name, *mode, new.clone(), old.clone())),
        }
    }
    Ok(all)
}

/// The folder under etc in which the databases are made.
pub(crate) const BUILD: &str = ".account-build";

/// Put a staged master.passwd in its place, and before it the databases from which the
/// system's own programs read the accounts, and passwd(5). pwd_mkdb(8) makes them, and
/// takes no file that it finds wrong.
///
/// It leaves no lock on what it installs. So it does that in a folder of ours, and the
/// new file has our lock before it has its name: another program never finds it free.
pub(crate) fn install(root: &Path, staged: &Path) -> Result<()> {
    let build = root.join("etc").join(BUILD);
    clear(&build)?;
    DirBuilder::new().mode(0o700).create(&build).map_err(|e| reason(&e))?;
    let put = make(&build, staged).and_then(|()| {
        for name in ["spwd.db", "pwd.db", "passwd"] {
            crate::store::io(crate::store::flush(&crate::store::io(File::open(build.join(name)))?))?;
            crate::store::io(fs::rename(build.join(name), root.join("etc").join(name)))?;
        }
        put_locked(root, &build.join(NAME), NAME)
    });
    put.and(clear(&build))
}
/// Remove that folder, if a writer that was lost left it.
pub(crate) fn clear(build: &Path) -> Result<()> {
    match fs::remove_dir_all(build) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(reason(&e)),
        _ => Ok(()),
    }
}
/// Give a new file, which nobody else knows yet, our lock and then its name under etc.
pub(crate) fn put_locked(root: &Path, new: &Path, name: &str) -> Result<()> {
    use crate::store::io;
    let file = io(File::open(new))?;
    io(bu_sys::process::flock(file.as_fd(), EXCLUSIVE_NOW))?;
    io(crate::store::flush(&file))?;
    io(fs::rename(new, root.join("etc").join(name)))?;
    LOCKS.lock().map_err(|_| "account locks poisoned")?.push(file);
    // This lets go of the old file, and makes sure that the locks are those of the names.
    lock(root)
}
fn make(build: &Path, staged: &Path) -> Result<()> {
    let mut command = Command::new("/usr/sbin/pwd_mkdb");
    command.arg("-p").arg("-d").arg(build).arg(staged);
    command.env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin").current_dir("/");
    // A key that ends this program must not end that one halfway.
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let done = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output();
    let done = done.map_err(|e| text!("/usr/sbin/pwd_mkdb: %s", e))?;
    if done.status.success() {
        return Ok(());
    }
    // A message can name a line by its number, and has none of its text.
    let why = String::from_utf8_lossy(&done.stderr).trim_end().replace('\n', "; ");
    // What the system's own program wrote.
    Err(text!("the accounts were not installed: %s", raw(why)))
}

/// The locks of the system's own programs, flock(2) of master.passwd and group. They are
/// those of the files by these names now, and a new file has its own before its name.
static LOCKS: Mutex<Vec<File>> = Mutex::new(Vec::new());
/// How long to wait for another program. vipw(8) has the lock for as long as its editor.
const PATIENCE: Duration = Duration::from_secs(5);
/// LOCK_EX and LOCK_NB.
const EXCLUSIVE_NOW: i32 = 2 | 4;

/// Take both. One that this process already has stays, unless its file has gone.
pub(crate) fn lock(root: &Path) -> Result<()> {
    if !used(root) {
        return Ok(());
    }
    let mut held = LOCKS.lock().map_err(|_| "account locks poisoned")?;
    let mut old = std::mem::take(&mut *held);
    for name in [NAME, "group"] {
        let path = root.join("etc").join(name);
        let own = old.iter().position(|file| still(file, &path).is_ok_and(|same| same));
        held.push(match own {
            Some(at) => old.swap_remove(at),
            None => lock_file(&path)?,
        });
    }
    Ok(())
}
/// Whether the name still leads to this file.
fn still(file: &File, path: &Path) -> std::io::Result<bool> {
    let (own, now) = (file.metadata()?, fs::symlink_metadata(path)?);
    Ok((own.dev(), own.ino()) == (now.dev(), now.ino()))
}
pub(crate) fn unlock() {
    if let Ok(mut held) = LOCKS.lock() {
        held.clear();
    }
}
fn lock_file(path: &Path) -> Result<File> {
    let failed = |e: std::io::Error| text!("%s: %s", shown_path(path), e);
    let mut waited = Duration::ZERO;
    loop {
        let file = OpenOptions::new().read(true).open(path).map_err(failed)?;
        match bu_sys::process::flock(file.as_fd(), EXCLUSIVE_NOW) {
            Ok(()) if still(&file, path).map_err(failed)? => return Ok(file),
            // Its holder has put a new file there.
            Ok(()) => continue,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(failed(e)),
        }
        if waited >= PATIENCE {
            return Err(text!("another program is changing %s, try again later", shown_path(path)));
        }
        let pause = Duration::from_millis(100);
        std::thread::sleep(pause);
        waited += pause;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 20000 * DAY + 3600;
    const MASTER: &[u8] = b"# of the system\n\
root:$6$salt$root:0:0::0:0:Charlie &:/root:/bin/sh\n\
toor:*:0:0::0:0:Bourne-again Superuser:/root:\n\
ann:$6$salt$ann:1001:1001:staff:0:0:Ann:/home/ann:/bin/sh\n\
bob:*LOCKED*$6$salt$bob:1002:1002::0:0:Bob:/home/bob:/bin/sh\n\
broken:x:1\n\
cid:$6$salt$cid:1003:1003:dialer:1728100000:1:Cid:/home/cid:/bin/sh\n";

    fn text(bytes: &[u8]) -> &str {
        std::str::from_utf8(bytes).unwrap()
    }
    /// What a change of the two views makes of the file.
    fn edit(change: impl Fn(&mut String, &mut String)) -> Result<String> {
        edit_named(&[], change)
    }
    fn edit_named(renames: &[(&str, &str)], change: impl Fn(&mut String, &mut String)) -> Result<String> {
        let [public, secret] = view(MASTER, NOW).map(|bytes| text(&bytes).to_owned());
        let (mut new, mut hidden) = (public, secret);
        change(&mut new, &mut hidden);
        let lifetime = |class: &[u8]| (class == b"staff").then_some(90 * DAY);
        let renames: Vec<_> = renames.iter().map(|(old, new)| (old.as_bytes().into(), new.as_bytes().into())).collect();
        let merged = merge(MASTER, [new.as_bytes(), hidden.as_bytes()], &renames, NOW, &lifetime);
        merged.map(|bytes| text(&bytes).to_owned())
    }
    fn line<'a>(all: &'a str, name: &str) -> &'a str {
        all.lines().find(|line| line.starts_with(&format!("{name}:"))).unwrap()
    }
    fn set(all: &mut String, name: &str, line: &str) {
        let old = self::line(all, name).to_owned();
        *all = all.replace(&old, line);
    }

    #[test]
    fn what_no_command_changes_stays_to_the_byte() {
        assert_eq!(edit(|_, _| ()).unwrap(), text(MASTER));
        let shell = edit(|public, _| set(public, "ann", "ann:x:1001:1001:Ann:/home/ann:/bin/csh")).unwrap();
        assert_eq!(shell, text(MASTER).replace("ann:/bin/sh", "ann:/bin/csh"));
    }
    #[test]
    fn the_view_for_an_edit() {
        let [public, secret] = view(MASTER, NOW).map(|bytes| text(&bytes).to_owned());
        assert!(public.starts_with("# of the system\nroot:x:0:0:Charlie &:/root:/bin/sh\n"));
        assert!(public.contains("\nbroken:x:1\n"));
        assert_eq!(line(&secret, "bob"), "bob:!$6$salt$bob:::::::");
        // The password is due within day 20001, so that a login says so from the next day on.
        assert_eq!(line(&secret, "cid"), "cid:$6$salt$cid:1::20001:::0:");
    }
    #[test]
    fn a_new_password_lasts_as_long_as_its_class_says() {
        let new = |name: &str| {
            edit(|_, secret| set(secret, name, &format!("{name}:$6$new$hash:20000::::::"))).unwrap()
        };
        let due = NOW + 90 * DAY;
        assert_eq!(line(&new("ann"), "ann"), format!("ann:$6$new$hash:1001:1001:staff:{due}:0:Ann:/home/ann:/bin/sh"));
        assert_eq!(line(&new("root"), "root"), "root:$6$new$hash:0:0::0:0:Charlie &:/root:/bin/sh");
        // The day when the old one was due does not count for the new one.
        let cid = edit(|_, secret| {
            let old = line(secret, "cid").to_owned();
            let fields: Vec<_> = old.split(':').collect();
            set(secret, "cid", &format!("cid:$6$new$hash:20000::{}:::0:", fields[4]));
        });
        assert_eq!(line(&cid.unwrap(), "cid"), "cid:$6$new$hash:1003:1003:dialer:0:1:Cid:/home/cid:/bin/sh");
    }
    #[test]
    fn locks_and_ends() {
        let with = |name: &str, row: &str| {
            let row = row.to_owned();
            edit(|_, secret| set(secret, name, &row)).map(|all| line(&all, name).to_owned())
        };
        let ann = |password: &str, change: &str, expire: &str| {
            Ok(format!("ann:{password}:1001:1001:staff:{change}:{expire}:Ann:/home/ann:/bin/sh"))
        };
        assert_eq!(with("ann", "ann:!$6$salt$ann:::::::"), ann("*LOCKED*$6$salt$ann", "0", "0"));
        assert_eq!(with("ann", "ann:$6$salt$ann:0::::::"), ann("$6$salt$ann", "1", "0"));
        assert_eq!(with("ann", "ann:$6$salt$ann::::::20100:"), ann("$6$salt$ann", "0", "1736640000"));
        // The first day of all is past, and 0 would be never.
        assert_eq!(with("ann", "ann:$6$salt$ann::::::0:"), ann("$6$salt$ann", "0", "1"));
        assert!(with("bob", "bob:$6$salt$bob:::::::").unwrap().starts_with("bob:$6$salt$bob:1002:"));
        for refused in ["::5::::", ":::::3:", "::::7:::", ":::90::::", ":19000::::::"] {
            let row = format!("ann:$6$salt$ann{refused}");
            let fields = row.split(':').count();
            let row = if fields < 9 { row + ":" } else { row };
            let row: Vec<_> = row.split(':').take(9).collect();
            let why = with("ann", &row.join(":")).unwrap_err();
            assert!(why.text().unwrap().contains("has no place for"), "{refused}");
        }
    }
    #[test]
    fn new_names_and_new_accounts() {
        // usermod puts the account with the new name at the end.
        let moved = |all: &mut String, name: &str, new: &str| {
            let old = format!("{}\n", line(all, name));
            *all = all.replace(&old, "") + new + "\n";
        };
        let renamed = edit_named(&[("ann", "eva")], |public, secret| {
            moved(public, "ann", "eva:x:1001:1001:Ann:/home/ann:/bin/sh");
            moved(secret, "ann", "eva:$6$salt$ann:::::::");
        });
        assert_eq!(line(&renamed.unwrap(), "eva"), "eva:$6$salt$ann:1001:1001:staff:0:0:Ann:/home/ann:/bin/sh");
        let renamed = edit_named(&[("cid", "eva")], |public, secret| {
            let row = line(secret, "cid").replacen("cid:", "eva:", 1);
            moved(public, "cid", "eva:x:1003:1003:Cid:/home/cid:/bin/sh");
            moved(secret, "cid", &row);
        });
        let same = "eva:$6$salt$cid:1003:1003:dialer:1728100000:1:Cid:/home/cid:/bin/sh";
        assert_eq!(line(&renamed.unwrap(), "eva"), same);
        let added = edit(|public, secret| {
            public.push_str("dan:x:1004:1004::/home/dan:/bin/sh\n");
            secret.push_str("dan:!:20000:0:99999:7:::\n");
        });
        assert_eq!(line(&added.unwrap(), "dan"), "dan:*:1004:1004::0:0::/home/dan:/bin/sh");
        let gone = edit(|public, secret| {
            *public = public.replace("ann:x:1001:1001:Ann:/home/ann:/bin/sh\n", "");
            *secret = secret.replace("ann:$6$salt$ann:::::::\n", "");
        });
        assert_eq!(gone.unwrap(), text(MASTER).replace("ann:$6$salt$ann:1001:1001:staff:0:0:Ann:/home/ann:/bin/sh\n", ""));
        assert!(edit(|public, _| public.push_str("dan:x:1004:1004::/:/bin/sh\n")).is_err());
    }
    #[test]
    fn a_login_sees_locks_and_dates() {
        let warning = |class: &[u8]| (class == b"dialer").then_some(14);
        let at = |now: u64, name: &str| {
            let [public, secret] = login_view(MASTER, now, &warning).map(|bytes| text(&bytes).to_owned());
            assert!(public.contains("broken:\n"));
            line(&secret, name).to_owned()
        };
        let read = |now: u64, name: &str| {
            let row = at(now, name);
            let row = parse::Shadow::parse(row.as_bytes()).unwrap();
            let today = (now / DAY) as u32;
            (row.expired(today), row.password_age(today))
        };
        use parse::PasswordAge::*;
        assert_eq!(read(NOW, "ann"), (false, Current));
        assert_eq!(read(NOW, "bob"), (true, Current));
        assert_eq!(read(NOW, "cid"), (true, Current));
        let due = 1728100000;
        assert_eq!(read(due - 1, "cid").1, Current);
        assert_eq!(read(due, "cid").1, ChangeRequired);
        let row = at(due - 1, "cid");
        let notice = parse::Shadow::parse(row.as_bytes()).unwrap().notice(((due - 1) / DAY) as u32);
        assert_eq!(notice.unwrap(), "Warning: your password will expire in 1 day.");
    }
    #[test]
    fn a_file_by_hand_is_looked_at() {
        let wrong = |new: &str| looks_wrong(MASTER, new.as_bytes());
        let old = text(MASTER);
        assert_eq!(wrong(old), None);
        assert_eq!(wrong(&old.replace("Ann:", "")).unwrap(), "invalid master.passwd entry on line 4");
        assert_eq!(wrong(&(old.to_owned() + "bob:*:7:7::0:0::/:\n")).unwrap(), "a second master.passwd entry of 'bob'");
        assert_eq!(wrong(old.trim_end()).unwrap(), "incomplete master.passwd file");
        assert_eq!(wrong(&old.replace(":0:0:", ":9:0:")).unwrap(), "no account has the user ID 0");
    }
    #[test]
    fn groups_say_that_they_have_no_password() {
        let old = b"wheel:*:0:root\nodd:x:5:\n";
        let new = b"wheel:*:0:root,ann\nodd:x:5:\nann:x:1001:\nset:$6$a$b:7:\n";
        assert_eq!(text(&public_group(new, old)), "wheel:*:0:root,ann\nodd:x:5:\nann:*:1001:\nset:$6$a$b:7:\n");
    }
}
