//! Starting a session as an account, shared by login, su, runuser, sulogin,
//! vlock, and sudo. There is no pluggable module layer: each program
//! authenticates its own way, then reads the account files through these checks
//! and becomes the account through bu-sys.
//!
//! 1. `inspect` and `validate`: a strict passwd entry, a shadow line, not
//!    expired, and a shell listed in `/etc/shells`.
//! 2. `grant_terminal`: the session's terminal becomes the account's, mode
//!    0620, group tty. The system console stays root's 0600.
//! 3. `take_identity`: supplementary groups, then the group IDs, then the user
//!    IDs, each read back; for a target other than root, regaining uid 0 must
//!    then fail.
use bu_accounts::{master, parse, today, Account, Database};
use bu_sys::accounts::{class, session as sys};
pub use bu_sys::accounts::session::{become_root, caller_uid, groups, real_uid, Secret};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::{fchown, MetadataExt, PermissionsExt},
    },
    path::Path,
};

/// The commands here do not speak the user's language yet.
type Result<T> = std::result::Result<T, String>;

/// The group that owns terminals, tty.
pub const TTY_GROUP: u32 = if cfg!(target_os = "freebsd") { 4 } else { 5 };
/// The mode of a session's terminal: its group can write messages to it.
pub const TTY_MODE: u32 = 0o620;
/// The PATH an administrative command receives (sudo resets to it).
pub const SECURE_PATH: &str = if cfg!(target_os = "freebsd") {
    "/sbin:/bin:/usr/sbin:/usr/bin:/usr/local/sbin:/usr/local/bin"
} else {
    "/usr/sbin:/usr/bin:/sbin:/bin"
};
/// The file that keeps out everyone but root, as nologin(5) names it.
pub const NOLOGIN: &str = if cfg!(target_os = "freebsd") { "/var/run/nologin" } else { "/etc/nologin" };

/// `/etc/login.defs`: one `KEY value` per line, `#` comments. A missing or
/// unreadable file, or a malformed value, keeps the secure default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginDefs {
    /// The file creation mask a session starts with (`UMASK`, octal), if the file gives one.
    pub umask: Option<u32>,
    /// Whether login accepts uid 0 on a line that is not local, such as a
    /// pseudo-terminal (`ROOT_LOGIN`), if the file says. Root logs in on the
    /// local console and virtual terminals whatever this says.
    pub root_login: Option<bool>,
    /// Seconds a refused authentication waits before it answers (`FAIL_DELAY`; default 2).
    pub fail_delay: u32,
}
impl Default for LoginDefs {
    fn default() -> Self {
        Self {
            umask: None,
            root_login: None,
            fail_delay: 2,
        }
    }
}
impl LoginDefs {
    pub fn parse(text: &str) -> Self {
        let mut defs = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            // A comment can follow the value.
            let line = line.split_once(" #").map_or(line, |(line, _)| line);
            let mut words = line.split_whitespace();
            let (Some(key), Some(value), None) = (words.next(), words.next(), words.next()) else {
                continue;
            };
            match key {
                "UMASK" => {
                    if let Ok(mask) = u32::from_str_radix(value, 8) {
                        if mask <= 0o777 {
                            defs.umask = Some(mask);
                        }
                    }
                }
                "ROOT_LOGIN" => defs.root_login = Some(value == "yes"),
                "FAIL_DELAY" => {
                    if let Ok(seconds) = value.parse::<u32>() {
                        defs.fail_delay = seconds.min(60);
                    }
                }
                _ => {}
            }
        }
        defs
    }
    pub fn read(root: &Path) -> Self {
        fs::read_to_string(root.join("etc/login.defs"))
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }
    /// The umask of a session that starts anew.
    pub fn new_umask(&self) -> u32 {
        self.umask.unwrap_or(0o022)
    }
    /// The umask of a session for `account` that starts from one with the umask
    /// `before`, as pam_umask(8) gives it in Debian. A umask= item in the comment
    /// of the account comes first, then UMASK. For a user whose primary group has
    /// the user's name, the group gets the bits of the owner.
    pub fn session_umask(&self, root: &Path, account: &Account, before: u32) -> u32 {
        let own = account.gecos.split(',').find_map(|item| {
            let (key, value) = item.split_once('=')?;
            let mask = u32::from_str_radix(value.trim_end(), 8).ok()?;
            (key.eq_ignore_ascii_case("umask") && mask <= 0o777).then_some(mask)
        });
        if let Some(mask) = own {
            return mask;
        }
        if cfg!(target_os = "freebsd") {
            // login.conf(5) has it, and gives nobody the bits of a group of one's own.
            let mask = class::text(&account.name, "umask");
            let mask = mask.and_then(|mask| u32::from_str_radix(&mask, 8).ok()).filter(|mask| *mask <= 0o777);
            return mask.or(self.umask).unwrap_or(before);
        }
        let mask = self.umask.unwrap_or(before);
        let group = fs::read(root.join("etc/group")).unwrap_or_default();
        let private = group
            .split(|b| *b == b'\n')
            .filter_map(parse::Group::parse)
            .find(|g| g.gid == account.gid)
            .is_some_and(|g| g.fields[0] == account.name.as_bytes());
        if account.uid == 0 || !private {
            return mask;
        }
        mask & !0o070 | mask >> 3 & 0o070
    }
    /// Wait the failure delay. The wait is fixed: it does not depend on why
    /// the authentication failed.
    pub fn fail_wait(&self) {
        std::thread::sleep(std::time::Duration::from_secs(u64::from(self.fail_delay)));
    }
}

/// The login shells `/etc/shells` lists: absolute paths, one per line.
pub fn shells(root: &Path) -> Vec<String> {
    fs::read_to_string(root.join("etc/shells"))
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#') && parse::absolute(line.as_bytes()))
        .map(str::to_owned)
        .collect()
}

/// An account that passed `validate`, with its shadow password field.
pub struct Entry {
    pub account: Account,
    hash: String,
}
impl Entry {
    /// Compare `password` with the stored hash, whatever the hash's age. The
    /// caller acts on `Status::age` itself.
    pub fn check(&self, password: &[u8]) -> bu_crypt::Checked {
        bu_crypt::check(self.hash.as_bytes(), password)
    }
    /// Whether some password could match. If not, the field is empty, locked,
    /// or a hash that this system cannot check.
    pub fn password_usable(&self) -> bool {
        bu_crypt::can_check(self.hash.as_bytes())
    }
    /// Whether passwd(1) or usermod(8) has locked the password.
    pub fn locked(&self) -> bool {
        self.hash.starts_with('!')
    }
    /// Whether nobody can check the hash for want of the program that has its method.
    pub fn lacks_program(&self) -> bool {
        self.check(b"").lacks
    }
    /// Whether the account has no password at all.
    pub fn empty(&self) -> bool {
        self.hash.is_empty()
    }
    /// Whether the field holds a hash that this system cannot check, given
    /// that nobody has checked it.
    pub fn foreign_hash(&self) -> bool {
        bu_crypt::is_hash(self.hash.as_bytes())
    }
}

/// What the account files say about one account, before any policy.
pub struct Status {
    pub entry: Entry,
    pub expired: bool,
    /// The login shell is listed in `/etc/shells`.
    pub shell_listed: bool,
    pub age: parse::PasswordAge,
    /// What the account's owner has to know of that age.
    pub notice: Option<String>,
}

/// Look up `name` for a program whose policy differs from `validate`'s, such
/// as runuser, which root uses to run service accounts.
pub fn inspect(root: &Path, name: &str) -> Result<Status> {
    inspect_in(&Database::read_for_login(root).map_err(|why| why.lossy())?, root, name)
}
/// The account of a name, and whether its login shell is in `/etc/shells`, for a program
/// whose modules say who gets in.
pub fn known(root: &Path, name: &str) -> Option<(Account, bool)> {
    let account = Database::read_public(root).ok()?.account(name)?;
    let listed = shells(root).contains(&account.shell);
    Some((account, listed))
}
/// The same with files that have been read.
pub fn inspect_in(db: &Database, root: &Path, name: &str) -> Result<Status> {
    let account = db.account(name).ok_or("unknown or malformed account")?;
    let shadow = db.shadow(name).ok_or("no usable shadow entry")?;
    let today = today();
    let shell_listed = shells(root).contains(&account.shell);
    Ok(Status {
        expired: shadow.expired(today),
        shell_listed,
        age: shadow.password_age(today),
        notice: shadow.notice(today),
        entry: Entry {
            account,
            hash: std::str::from_utf8(shadow.fields[1]).unwrap_or("").to_owned(),
        },
    })
}

/// The rows with passwords, as bytes, whatever the modes of the files: those of
/// shadow(5), and those of passwd(5), where x stands for a password that is
/// elsewhere, and so for none.
fn password_rows(root: &Path) -> Vec<u8> {
    let read = |name: &str| fs::read(root.join("etc").join(name)).unwrap_or_default();
    if master::used(root) {
        return read(master::NAME);
    }
    let text = read("passwd");
    let rows = text.split(|&b| b == b'\n').map(|row| {
        let mut fields = row.splitn(3, |&b| b == b':');
        let name = fields.next().unwrap_or_default();
        let password = fields.next().filter(|field| *field != b"x").unwrap_or(b"!");
        [name, password, b""].join(&b':')
    });
    rows.chain([read("shadow")]).collect::<Vec<_>>().join(&b'\n')
}

/// Whether a row of these files names `name` with a password in it,
/// whether or not `inspect` can check it: a second field that is not empty
/// and does not start with `!` or `*` (shadow(5)). A hash of another method still
/// counts. A file that cannot be read holds no password.
pub fn holds_password(root: &Path, name: &str) -> bool {
    let text = password_rows(root);
    text.split(|&b| b == b'\n').any(|row| {
        let mut fields = row.split(|&b| b == b':');
        fields.next() == Some(name.as_bytes())
            && fields.next().is_some_and(|field| {
                !field.is_empty() && !field.starts_with(b"!") && !field.starts_with(b"*")
            })
    })
}

/// Whether some account that is not locked has a hash of a method that nobody here has.
pub fn unknown_methods(root: &Path) -> bool {
    let text = password_rows(root);
    let mut fields = text.split(|&b| b == b'\n').filter_map(|row| row.split(|&b| b == b':').nth(1));
    fields.any(|field| bu_crypt::is_hash(field) && !bu_crypt::knows(field))
}

/// The account `name` may start a session at all. Each refusal says why, for
/// the authentication log; programs show the user only a generic message.
pub fn validate(root: &Path, name: &str) -> Result<Entry> {
    let status = inspect(root, name)?;
    if status.expired {
        return Err("account expired".into());
    }
    if !status.shell_listed {
        return Err("login shell not listed in /etc/shells".into());
    }
    Ok(status.entry)
}

/// Look up an account (for a caller's name) without session checks.
pub fn account_by_uid(root: &Path, uid: u32) -> Option<Account> {
    // Not /etc/shadow, which only root can read.
    let db = Database::read_public(root).ok()?;
    db.passwd
        .lines()
        .filter_map(|l| parse::Passwd::parse(l.as_bytes()))
        .find(|p| p.uid == uid)
        .and_then(|p| db.account(std::str::from_utf8(p.fields[0]).ok()?))
}

/// Whether su lets somebody ask to be `target`, before the password. On FreeBSD only
/// members of wheel, the group 0, may become root, and each account with the number 0 is
/// root. As with FreeBSD's su, the accounts say who is a member, not the process.
pub fn may_become(root: &Path, caller: u32, target: &str) -> bool {
    if !master::used(root) {
        return true;
    }
    let Ok(db) = Database::read_public(root) else {
        return false;
    };
    let entries = |name: &str| db.passwd.lines().filter_map(|l| parse::Passwd::parse(l.as_bytes()))
        .any(|p| p.uid == 0 && p.fields[0] == name.as_bytes());
    caller == 0 || !entries(target)
        || account_by_uid(root, caller).is_some_and(|a| a.gid == 0 || a.groups.contains(&0))
}

/// The real user's name for a log record, or the number when no account names it.
pub fn caller_name(root: &Path) -> String {
    let uid = caller_uid();
    account_by_uid(root, uid).map(|a| a.name).unwrap_or_else(|| uid.to_string())
}

/// Whether login may start a root session on the terminal named `tty`
/// (`terminal_name`): on the local console and virtual terminals whatever
/// `ROOT_LOGIN` says, on another line as it says. Without the item root logs in
/// on every line, as in Debian, but on Breenix only on the local ones.
///
/// On FreeBSD it is ttys(5) that says which terminals are secure, and only on those
/// root logs in, unless `ROOT_LOGIN` says something.
pub fn root_may_log_in(defs: &LoginDefs, tty: &str) -> bool {
    if cfg!(target_os = "freebsd") {
        let ttys = fs::read_to_string("/etc/ttys").unwrap_or_default();
        return defs.root_login.unwrap_or_else(|| secure(&ttys, tty));
    }
    let local = tty == "console"
        || tty.strip_prefix("tty").is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6"));
    local || defs.root_login.unwrap_or(!cfg!(target_os = "breenix"))
}

/// Whether ttys(5) has the word `secure` for a terminal. The second field is a command,
/// which can be in quotes.
fn secure(ttys: &str, tty: &str) -> bool {
    let line = ttys.lines().filter_map(|line| line.trim_start().strip_prefix(tty));
    let mut line = line.filter(|rest| rest.starts_with([' ', '\t']));
    let Some(rest) = line.next().map(str::trim_start) else {
        return false;
    };
    let flags = match rest.strip_prefix('"') {
        Some(rest) => rest.split_once('"').map_or("", |(_, flags)| flags),
        None => rest,
    };
    let flags = flags.split('#').next().unwrap_or_default();
    flags.split_whitespace().any(|word| word == "secure")
}

/// Why this account may not log in now, on this terminal and from this address, which
/// its class in login.conf(5) can say. The class can also name a file like nologin(5).
pub fn barred(account: &Account, tty: Option<&str>, address: Option<&str>) -> Option<String> {
    if !cfg!(target_os = "freebsd") {
        return None;
    }
    if let Some(why) = class::refusal(&account.name, tty, address) {
        return Some(why.into());
    }
    let closed = class::text(&account.name, "nologin").filter(|file| Path::new(file).exists());
    closed.filter(|_| !passes_nologin(account)).map(|_| "nologin".into())
}
/// Whether nologin(5) does not count for the account: that is root, and on FreeBSD
/// whoever has a class that says so.
pub fn passes_nologin(account: &Account) -> bool {
    account.uid == 0 || class::flag(&account.name, "ignorenologin")
}

/// The terminal's device number, when `fd` is a character device.
fn device(fd: BorrowedFd<'_>) -> Option<fs::Metadata> {
    let file = fs::File::from(fd.try_clone_to_owned().ok()?);
    let meta = file.metadata().ok()?;
    (meta.mode() & 0o170000 == 0o020000).then_some(meta)
}

/// The session's terminal by name: `console`, `tty1`..`tty6` or `pts/N`;
/// no name when `fd` is not one of them.
pub fn terminal_name(fd: BorrowedFd<'_>) -> Option<String> {
    let rdev = device(fd)?.rdev();
    let same = |path: &Path| fs::metadata(path).is_ok_and(|m| m.rdev() == rdev);
    if same(Path::new("/dev/console")) {
        return Some("console".into());
    }
    if let Some(n) = (1..=6).find(|n| same(Path::new(&format!("/dev/tty{n}")))) {
        return Some(format!("tty{n}"));
    }
    let mut pts = fs::read_dir("/dev/pts").into_iter().flatten().flatten();
    if let Some(name) = pts.find_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        same(&entry.path()).then(|| format!("pts/{name}"))
    }) {
        return Some(name);
    }
    // macOS names its terminals /dev/ttysNNN. The generic /dev/tty names
    // the caller's terminal, not a device of its own, so it is skipped.
    fs::read_dir("/dev").ok()?.flatten().find_map(|entry| {
        let name = entry.file_name().into_string().ok()?;
        (name.starts_with("tty") && name != "tty" && same(&entry.path())).then_some(name)
    })
}

/// The name of the terminal on standard input, as `terminal_name` gives it.
pub fn stdin_terminal() -> Option<String> {
    terminal_name(std::io::stdin().as_fd())
}

/// Give the terminal on `fd` to the account, mode 0620, group tty. The system
/// console is root's 0600 and is not given away.
pub fn grant_terminal(fd: BorrowedFd<'_>, account: &Account) -> Result<()> {
    grant_terminal_as(fd, account, TTY_GROUP, TTY_MODE)
}
/// The same with another group and mode, as login.defs(5) can name them.
pub fn grant_terminal_as(
    fd: BorrowedFd<'_>,
    account: &Account,
    group: u32,
    mode: u32,
) -> Result<()> {
    match terminal_name(fd).as_deref() {
        None => Err("standard input is not a terminal".into()),
        Some("console") => Ok(()),
        Some(_) => set_terminal(fd, account.uid, group, mode),
    }
}

/// Return the terminal on `fd` to root (getty does this when it serves the
/// terminal again).
pub fn return_terminal(fd: BorrowedFd<'_>) -> Result<()> {
    match terminal_name(fd).as_deref() {
        None | Some("console") => Ok(()),
        Some(_) => set_terminal(fd, 0, TTY_GROUP, TTY_MODE),
    }
}

fn set_terminal(fd: BorrowedFd<'_>, uid: u32, group: u32, mode: u32) -> Result<()> {
    fchown(fd, Some(uid), Some(group)).map_err(|e| format!("fchown terminal: {}", bu_diag::file_error(&e)))?;
    let file = fs::File::from(fd.try_clone_to_owned().map_err(|e| bu_diag::file_error(&e))?);
    file.set_permissions(fs::Permissions::from_mode(mode))
        .map_err(|e| format!("fchmod terminal: {}", bu_diag::file_error(&e)))
}

/// The owner, the group, and the mode of a terminal.
pub struct Rights(u32, u32, u32);
/// Those of the terminal on `fd`, for `put_back`.
pub fn terminal_rights(fd: BorrowedFd<'_>) -> Option<Rights> {
    let about = fs::File::from(fd.try_clone_to_owned().ok()?).metadata().ok()?;
    Some(Rights(about.uid(), about.gid(), about.mode() & 0o7777))
}
pub fn put_back(fd: BorrowedFd<'_>, rights: &Rights) -> Result<()> {
    set_terminal(fd, rights.0, rights.1, rights.2)
}

/// The owner of the terminal on `fd`.
pub fn terminal_owner(fd: BorrowedFd<'_>) -> Option<u32> {
    let file = fs::File::from(fd.try_clone_to_owned().ok()?);
    file.metadata().ok().map(|m| m.uid())
}

/// Take the account's groups, then its group IDs, then its user IDs.
pub fn take_identity(account: &Account) -> Result<()> {
    sys::take_identity(&account.name, account.uid, account.gid, &account.groups)
}

/// A login environment, replacing the caller's: HOME, USER, LOGNAME, SHELL,
/// PATH and a TERM made of printable characters.
pub fn login_environment(account: &Account, term: Option<&str>) -> Vec<String> {
    let path = if account.uid == 0 {
        "/usr/sbin:/usr/bin:/sbin:/bin:/usr/local/bin"
    } else {
        "/usr/bin:/bin:/usr/local/bin"
    };
    let mut environment = vec![
        format!("HOME={}", account.home),
        format!("USER={}", account.name),
        format!("LOGNAME={}", account.name),
        format!("SHELL={}", account.shell),
        format!("PATH={path}"),
    ];
    // What the class of login.conf(5) sets counts before these.
    let own = class::variables(&account.name).into_iter().filter(|(name, _)| name != "TERM");
    environment.extend(own.filter_map(|(name, value)| Some(format!("{}={}", name.to_str()?, value.to_str()?))));
    if let Some(term) = term.filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_graphic())) {
        environment.push(format!("TERM={term}"));
    }
    environment
}

/// The variables that a file such as /etc/environment sets, a line for each, which a
/// backslash joins with the next. A value can be in quotes, and `export` before the name
/// counts for nothing. The last line of a name counts, as on Debian.
fn variables(text: &str) -> BTreeMap<String, String> {
    const QUOTES: [char; 2] = ['"', '\''];
    let mut found = BTreeMap::new();
    let mut whole = String::new();
    for line in text.lines() {
        let joined = line.strip_suffix('\\').filter(|line| !line.contains('#'));
        whole.push_str(joined.unwrap_or(line.split('#').next().unwrap_or_default().trim_end()));
        if joined.is_some() {
            continue;
        }
        let line = std::mem::take(&mut whole);
        let line = line.trim_start();
        let Some((name, value)) = line.strip_prefix("export ").unwrap_or(line).split_once('=') else {
            continue;
        };
        let is_name = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        let inner = value.strip_prefix(QUOTES);
        let value = inner.map_or(value, |inner| inner.strip_suffix(QUOTES).unwrap_or(inner));
        if is_name {
            found.insert(name.into(), value.into());
        }
    }
    found
}

/// The variables that the system gives each session of the user, whatever the caller or the
/// client has: those of /etc/environment and then /etc/default/locale, as Debian's login, su,
/// and sshd set them, also in place of HOME, PATH, and the like. On Breenix also the time
/// zone of its desktop, where neither file nor /etc/localtime says one. Each name is there
/// once.
pub fn system_variables(user: &str) -> Vec<(String, String)> {
    let read = |path| variables(&fs::read_to_string(path).unwrap_or_default());
    let mut found = read("/etc/environment");
    found.extend(read("/etc/default/locale"));
    with_own(found, user)
}
/// The same where the files do not count.
pub fn own_variables(user: &str) -> Vec<(String, String)> {
    with_own(BTreeMap::new(), user)
}
fn with_own(mut found: BTreeMap<String, String>, user: &str) -> Vec<(String, String)> {
    found.insert("MAIL".into(), format!("/var/mail/{user}"));
    if cfg!(target_os = "breenix") && !Path::new("/etc/localtime").exists() {
        let zone = fs::read_to_string("/etc/desktop-zone").unwrap_or_default();
        if !matches!(zone.trim(), "" | "UTC") {
            found.entry("TZ".into()).or_insert_with(|| zone.trim().into());
        }
    }
    found.into_iter().collect()
}

/// Enter the home. When it is unavailable, login and sulogin go to `/`, and the
/// other programs stay where they are, each with the message of its original.
pub fn enter_home(program: &str, account: &Account, home: &OsStr) -> Result<()> {
    let Err(error) = std::env::set_current_dir(home) else {
        return Ok(());
    };
    let (home, why) = (home.display(), bu_diag::file_error(&error));
    match program {
        "login" | "sulogin" => {
            let who = if program == "login" { &account.name } else { program };
            bu_sys::eprintln!("{who}: {home}: change directory failed: {why}\nLogging in with home = \"/\".");
            std::env::set_current_dir("/").map_err(|e| bu_diag::file_error(&e))?;
        }
        "sudo" => bu_sys::eprintln!("sudo: unable to change directory to {home}: {why}"),
        _ => bu_sys::eprintln!("{program}: warning: cannot change directory to {home}: {why}"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_needs_no_shadow_file() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("bu-login-account-{}", std::process::id()));
        let etc = root.join("etc");
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(etc.join("passwd"), "ann:x:500:500::/home/ann:/bin/sh\n").unwrap();
        std::fs::write(etc.join("group"), "ann:x:500:\n").unwrap();
        std::fs::write(etc.join("shadow"), "ann:!:1::::::\n").unwrap();
        let closed = std::fs::Permissions::from_mode(0);
        std::fs::set_permissions(etc.join("shadow"), closed).unwrap();
        let name = |uid| account_by_uid(&root, uid).map(|account| account.name);
        assert_eq!(name(500).as_deref(), Some("ann"));
        assert_eq!(name(501), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn login_defs_keep_secure_defaults() {
        assert_eq!(LoginDefs::parse(""), LoginDefs::default());
        let defs = LoginDefs::parse("# site\nUMASK 027\nROOT_LOGIN yes\nFAIL_DELAY 3\n");
        assert_eq!((defs.umask, defs.root_login, defs.fail_delay), (Some(0o027), Some(true), 3));
        let defs = LoginDefs::parse("UMASK 99\nUMASK 1022\nROOT_LOGIN Yes\nFAIL_DELAY -1\nROOT_LOGIN yes extra\n");
        assert_eq!(defs, LoginDefs { root_login: Some(false), ..LoginDefs::default() });
    }

    #[test]
    fn the_locale_file_sets_variables() {
        let text = "# system\nLANG=en_US.UTF-8\nLC_TIME=\"C.UTF-8\" # 24 hours\nexport LC_PAPER='C'\n\
                    LC_NAME = no\nLC_ADDRESS=\nno\n=no\nLANG=C.UTF-8\nA=\"x y\nB=1 \\\n2\n#\\\nC==a\"b\"\n";
        let expected = [
            ("LANG", "C.UTF-8"),
            ("LC_TIME", "C.UTF-8"),
            ("LC_PAPER", "C"),
            ("LC_ADDRESS", ""),
            ("A", "x y"),
            ("B", "1 2"),
            ("C", "=a\"b\""),
        ];
        assert_eq!(variables(text), expected.map(|(name, value)| (name.into(), value.into())).into());
    }

    #[test]
    fn root_logs_in_locally_and_remotely_only_when_permitted() {
        let shipped = LoginDefs::parse("ROOT_LOGIN no\n");
        for tty in ["console", "tty1", "tty6"] {
            assert!(root_may_log_in(&shipped, tty), "{tty}");
        }
        for tty in ["pts/0", "tty7", "tty", "ttyS0", "-"] {
            assert!(!root_may_log_in(&shipped, tty), "{tty}");
        }
        assert!(root_may_log_in(&LoginDefs::parse("ROOT_LOGIN yes\n"), "pts/3"));
    }

    #[test]
    fn a_hash_matches_only_its_own_password() {
        let hash = bu_crypt::crypt(b"secret", "$6$rounds=1000$saltsalt").unwrap();
        let entry = Entry {
            account: Account {
                name: "ua".into(),
                uid: 2001,
                gid: 2001,
                gecos: String::new(),
                home: "/home/ua".into(),
                shell: "/bin/sh".into(),
                groups: vec![2001],
            },
            hash,
        };
        assert!(entry.check(b"secret").matches);
        assert!(!entry.check(b"secreT").matches && entry.password_usable());
    }
}
