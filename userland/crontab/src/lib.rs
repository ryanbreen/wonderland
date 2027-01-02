//! crontab
#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("user", Some('u'), Arg::Required),
    Spec::new("edit", Some('e'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("remove", Some('r'), Arg::Flag),
    Spec::new("dry-run", Some('n'), Arg::Flag),
    Spec::short_only("ask", 'i'),
    Spec::new("spool", Some('c'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP:&str="Usage: crontab [-u USER] [-e | -l | [-i] -r | [-n] [FILE]]\nInstall a personal schedule from FILE, defaulting to stdin. -n checks syntax only.\n-e opens VISUAL or EDITOR, -l lists the table, and -r removes it, after a question with -i.\n-c DIR operates without installed privileges on a private scratch spool.";
fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.to_owned())
}
/// Refusals worded as the reference words them: a usage error, which the
/// help text follows, or a bare line with no program name.
#[derive(Debug)]
enum Refusal {
    Usage(&'static str),
    Plain(String),
}
fn plain(line: impl Into<String>) -> io::Error {
    Refusal::Plain(line.into()).into()
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usage(s) => f.write_str(s),
            Self::Plain(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for Refusal {}
impl From<Refusal> for io::Error {
    fn from(refusal: Refusal) -> Self {
        io::Error::other(refusal)
    }
}
/// What the editor shows to who has no table yet.
const FRESH: &[u8] = b"\
# Each line is one job: five fields that say when, and the command for sh.
#
#   minute (0-59), hour (0-23), day of the month (1-31), month (1-12), and
#   day of the week (0-6, and Sunday is 0)
#
# A * stands for each of them, 1-5 for a range, 1,15 for a list, and */10 for
# every tenth. The times are those of this computer's clock.
#
# What a command prints comes as mail, and MAILTO=name sends it elsewhere.
# This would pack a folder at 5:30 every Monday:
#
#   30 5 * * 1 tar -czf docs.tgz docs
#
# m h dom mon dow command
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::rights::begin();
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            let mut out = io::stderr().lock();
            let _ = out.write_all(b"crontab: ");
            let _ = out.write_all(e.as_bytes());
            let _ = writeln!(out);

            return ExitCode::from(1);
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => return bu_sys::finish("crontab", writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                return bu_sys::finish(
                    "crontab",
                    writeln!(
                        bu_sys::stdout(),
                        "{}",
                        bu_diag::version_line("crontab", env!("CARGO_PKG_VERSION"))
                    ),
                )
            }
            _ => (),
        }
    }
    match run(parsed) {
        Ok(n) => ExitCode::from(n),
        Err(e) => {
            let _ = match e.get_ref().and_then(|e| e.downcast_ref::<Refusal>()) {
                Some(Refusal::Usage(s)) => {
                    writeln!(bu_sys::messages(), "crontab: usage error: {s}\n{HELP}")
                }
                Some(Refusal::Plain(s)) => writeln!(bu_sys::messages(), "{s}"),
                None => writeln!(bu_sys::messages(), "crontab: {}", bu_diag::file_error(&e)),
            };
            ExitCode::from(1)
        }
    }
}

use bu_cron::spool::{self, denied};
use std::{
    fs::{self, File, OpenOptions},
    io::BufRead,
    os::{
        fd::AsFd,
        unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::Command,
};
/// Whether the two lists, which READ reads, let ACCOUNT have a table. They do not ask who the
/// caller is: root cannot make one for an account that may have none.
fn allowed(uid: u32, account: u32, name: &OsStr, read: impl Fn(&str) -> io::Result<Vec<u8>>) -> io::Result<()> {
    if account == 0 {
        return Ok(());
    }
    let refused = || {
        let who = name.display();
        plain(match uid {
            0 => format!("The user {who} cannot use this program (crontab)"),
            _ => format!(
                "You ({who}) are not allowed to use this program (crontab)\nSee crontab(1) for more information"
            ),
        })
    };
    for (path, permit) in [(spool::ALLOW, true), (spool::DENY, false)] {
        match read(path) {
            Ok(bytes) => {
                return if bytes
                    .split(|&b| b == b'\n')
                    .any(|line| line.trim_ascii() == name.as_bytes())
                    == permit
                {
                    Ok(())
                } else {
                    Err(refused())
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            // A list that cannot be read refuses everyone, as crontab(1) says.
            Err(_) => return Err(refused()),
        }
    }
    Ok(())
}
/// What an installed set-user-ID or set-group-ID bit grants. The user's own files
/// and the editor never see it. There is one record, so that what is given up is gone for all.
struct Rights {
    uid: u32,
    gid: u32,
    root: bool,
    group: Option<u32>,
}
impl Rights {
    fn held() -> io::Result<Self> {
        let (uid, euid) = bu_sys::user_ids();
        let (gid, egid) = (bu_sys::real_gid(), bu_sys::effective_gid());
        if uid != euid && euid != 0 {
            return Err(denied());
        }
        Ok(Self {
            uid,
            gid,
            root: uid != euid,
            group: (gid != egid).then_some(egid),
        })
    }
    fn change(&self, root: Option<u32>, group: Option<u32>) -> io::Result<()> {
        use bu_sys::process::{setresgid, setresuid};
        // Root's ID changes the group's, so it is taken first and given up last.
        let raise = root == Some(0);
        if raise {
            setresuid(self.uid, 0, 0)?;
        }
        if let Some(gid) = group {
            setresgid(self.gid, gid, self.group.unwrap_or(gid))?;
        }
        if let Some(uid) = root.filter(|_| !raise) {
            setresuid(self.uid, uid, 0)?;
        }
        Ok(())
    }
    /// Act as the caller, and keep the way back.
    fn lower(&self) -> io::Result<()> {
        self.change(self.root.then_some(self.uid), self.group.map(|_| self.gid))?;
        self.check(self.uid, self.gid)
    }
    fn raise(&self) -> io::Result<()> {
        self.change(self.root.then_some(0), self.group)
    }
    /// Before a table changes: no signal ends this in the middle, which would leave a part of one
    /// behind, and in the installed spool no limit of the caller's does either.
    fn settle(&self) -> io::Result<()> {
        if self.root {
            bu_sys::process::setresuid(0, 0, 0)?;
            bu_sys::rights::raise_limits();
        }
        bu_sys::rights::all_signals().block().map(drop)
    }
    /// Act as the caller from now on. The record has no rights after that.
    fn give_up(&mut self) -> io::Result<()> {
        use bu_sys::process::{setresgid, setresuid};
        if self.root {
            setresuid(self.uid, 0, 0)?;
        }
        if self.group.is_some() {
            setresgid(self.gid, self.gid, self.gid)?;
        }
        if self.root {
            setresuid(self.uid, self.uid, self.uid)?;
        }
        (self.root, self.group) = (false, None);
        self.check(self.uid, self.gid)
    }
    fn check(&self, uid: u32, gid: u32) -> io::Result<()> {
        if bu_sys::user_ids() != (uid, uid) || bu_sys::effective_gid() != gid {
            return Err(denied());
        }
        Ok(())
    }
}
fn random(dir: &Path) -> io::Result<PathBuf> {
    let mut bytes = [0u8; 16];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(dir.join(format!(".cron-{:032x}", u128::from_ne_bytes(bytes))))
}
/// The right to change one table, which only one crontab has at a time: a locked file beside it.
/// cron does not ask for it, and passes over a name that starts with a dot.
struct Turn {
    path: PathBuf,
    _locked: File,
}
impl Turn {
    /// Wait for it. The system takes the lock from a crontab that ended, so what one left there
    /// stops nobody.
    fn take(table: &Path, owner: Option<(u32, u32)>) -> io::Result<Self> {
        let mut name = OsString::from(".lock-");
        name.push(table.file_name().ok_or_else(denied)?);
        let path = table.with_file_name(name);
        loop {
            let mut how = OpenOptions::new();
            how.write(true).mode(0o600).custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
            // proc_sys_fs(5), protected_regular: in a shared folder not even root opens a file of
            // another account with O_CREAT.
            let file = match how.open(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => match how.create_new(true).open(&path) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    new => new?,
                },
                old => old?,
            };
            let own = file.metadata()?;
            // After root, the account itself can come.
            if let Some((uid, gid)) = owner.filter(|(uid, _)| *uid != own.uid()) {
                std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
            }
            // LOCK_EX.
            bu_sys::process::flock(file.as_fd(), 2)?;
            match fs::symlink_metadata(&path) {
                Ok(there) if (there.dev(), there.ino()) == (own.dev(), own.ino()) => {
                    return Ok(Self { path, _locked: file })
                }
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                // The one before took this file away at its end.
                _ => {}
            }
        }
    }
}
impl Drop for Turn {
    fn drop(&mut self) {
        // The lock is still held here, so this is no file that another one has locked.
        let _ = fs::remove_file(&self.path);
    }
}
fn publish(path: &Path, data: &[u8], owner: Option<(u32, u32)>) -> io::Result<()> {
    let dir = path.parent().ok_or_else(denied)?;
    let temp = random(dir)?;
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    let result = f
        .write_all(data)
        .and_then(|_| match owner {
            Some((uid, gid)) => std::os::unix::fs::fchown(&f, Some(uid), Some(gid)),
            None => Ok(()),
        })
        .and_then(|_| f.sync_all())
        .and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
/// Report what is wrong with a table, as the reference does, from the name it was
/// read under.
fn checked(data: &[u8], name: &OsStr) -> io::Result<()> {
    let Err(e) = bu_cron::check(data) else {
        for line in bu_cron::warnings(data, true) {
            writeln!(bu_sys::messages(), "{line}")?;
        }
        return Ok(());
    };
    let fault = e.get_ref().and_then(|e| e.downcast_ref::<bu_cron::Fault>());
    Err(match fault {
        Some(f) if f.reason == bu_cron::NO_NEWLINE => {
            plain("new crontab file is missing newline before EOF, can't install.")
        }
        Some(f) => plain(format!(
            "\"{}\":{}: {}\nerrors in crontab file, can't install.",
            name.display(),
            f.line,
            f.reason
        )),
        None => e,
    })
}
/// Whether a table does nothing, as it has only comments and blank lines. An editor can give
/// each line an end of its own.
fn idle(data: &[u8]) -> bool {
    let mut lines = data.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    lines.all(|line| line.is_empty() || line.starts_with(b"#"))
}
/// Ask until the answer starts with y or n. The end of the input is no answer.
fn ask(question: &str, again: &str) -> io::Result<Option<bool>> {
    let mut input = io::stdin().lock();
    write!(bu_sys::stdout(), "{question}")?;
    bu_sys::stdout().flush()?;
    loop {
        let mut line = String::new();
        if input.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        match line.as_bytes()[0] {
            b'y' | b'Y' => return Ok(Some(true)),
            b'n' | b'N' => return Ok(Some(false)),
            _ => write!(bu_sys::messages(), "{again}")?,
        }
    }
}
enum Edited {
    Same,
    Table(Vec<u8>),
    /// The table still has errors, and its author does not want to go on, or it does nothing.
    Left,
}
fn edit(uid: u32, old: &[u8], fresh: bool, saved: &mut Option<PathBuf>) -> io::Result<Edited> {
    // As the reference does, the editor gets its file under TMPDIR. This runs
    // with the caller's own identity, after any spool privilege is set aside.
    let tmp = std::env::var_os("TMPDIR").filter(|t| !t.is_empty());
    let dir = random(tmp.as_deref().map_or(Path::new("/tmp"), Path::new))?;
    fs::DirBuilder::new().mode(0o700).create(&dir)?;
    let path = dir.join("table");
    let result = (|| {
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?
            .write_all(old)?;
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(std::env::var_os)
            .find(|x| !x.is_empty())
            .unwrap_or_else(|| "vi".into());
        use bu_sys::signal::{sigaction, Sigaction, SIGINT, SIGQUIT};
        // A caught disposition resets on exec, so the editor handles its own terminal signals.
        for sig in [SIGINT, SIGQUIT] {
            sigaction(sig, Some(&Sigaction::counted()), None)?;
        }
        *saved = Some(path.clone());
        loop {
            let mut line = editor.clone();
            line.push(" \"$1\"");
            let status = Command::new("/bin/sh")
                .arg("-c")
                .arg(line)
                .arg("crontab")
                .arg(&path)
                .status()?;
            if !status.success() {
                let how = match status.code() {
                    Some(n) => format!("exited with status {n}"),
                    None => "was killed".into(),
                };
                return Err(bad(&format!("\"{}\" {how}", editor.display())));
            }
            let data = spool::read(&path, uid)?;
            let unended: Vec<u8> = data.iter().copied().filter(|b| *b != b'\r').collect();
            if data == old || fresh && unended == old {
                return Ok(Edited::Same);
            }
            if fresh && idle(&data) {
                let text = "crontab: no crontab installed, as this one has only comments";
                writeln!(bu_sys::messages(), "{text}")?;
                return Ok(Edited::Left);
            }
            writeln!(bu_sys::messages(), "crontab: installing new crontab")?;
            let Err(e) = checked(&data, path.as_os_str()) else {
                return Ok(Edited::Table(data));
            };
            match e.get_ref().and_then(|e| e.downcast_ref::<Refusal>()) {
                Some(Refusal::Plain(text)) => writeln!(bu_sys::messages(), "{text}")?,
                _ => return Err(e),
            }
            let question = "Do you want to retry the same edit? (y/n) ";
            match ask(question, &format!("Enter Y or N\n{question}"))? {
                Some(true) => continue,
                Some(false) => return Ok(Edited::Left),
                None => return Err(bad("the table was not installed")),
            }
        }
    })();
    if saved.is_none() {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(dir);
    }
    result
}
fn run(p: Parsed<'_>) -> io::Result<u8> {
    let mut rights = Rights::held()?;
    let mut saved = None;
    let result = manage(p, &mut rights, &mut saved);
    if let Some(path) = saved {
        // Never access the caller's temporary tree with the spool identity.
        rights.give_up()?;
        if matches!(result, Ok(Done::Yes)) {
            let _ = fs::remove_file(&path);
            if let Some(dir) = path.parent() {
                let _ = fs::remove_dir(dir);
            }
        } else {
            let _ = writeln!(io::stderr(), "crontab: edits left in {}", path.display());
        }
    }
    result.map(|_| 0)
}
enum Done {
    Yes,
    /// Nothing was installed, and the edited file stays for its author.
    Left,
}
/// Debian's crontab puts three lines before an installed table and leaves them out of
/// a listing, so that a listing can be installed again. CRONTAB_NOHEADER=N keeps them.
fn body(data: &[u8]) -> &[u8] {
    let marks: [&[u8]; 3] = [b"# DO NOT EDIT THIS FILE", b"# (", b"# (Cron version"];
    let mut rest = data;
    if std::env::var_os("CRONTAB_NOHEADER").is_some_and(|v| v == "N") {
        return data;
    }
    for mark in marks {
        if !rest.starts_with(mark) {
            return data;
        }
        rest = match rest.iter().position(|c| *c == b'\n') {
            Some(i) => &rest[i + 1..],
            None => return data,
        };
    }
    rest
}
fn manage(p: Parsed<'_>, rights: &mut Rights, saved: &mut Option<PathBuf>) -> io::Result<Done> {
    let uid = rights.uid;
    let mut mode = "install";
    let mut scratch = None;
    let mut user = None;
    let mut question = false;
    let operation = |name| matches!(name, "edit" | "list" | "remove");
    for o in p.options {
        match o.name {
            "user" if uid == 0 => user = o.value,
            "user" => return Err(plain("must be privileged to use -u")),
            "spool" => scratch = o.value,
            "ask" => question = true,
            _ if mode == "install" => mode = o.name,
            name if operation(name) && operation(mode) => {
                return Err(Refusal::Usage("only one operation permitted").into())
            }
            _ => return Err(bad("conflicting actions")),
        }
    }
    if operation(mode) && !p.operands.is_empty() {
        return Err(Refusal::Usage("no arguments permitted after this option").into());
    }
    if mode == "dry-run" && p.operands.is_empty() {
        return Err(Refusal::Usage("file name must be specified for replace").into());
    }
    if p.operands.len() > 1 {
        return Err(bad("wrong number of files"));
    }
    bu_sys::replace_umask(0o077);
    // The account a shared spool's table belongs to, and that spool's group.
    let mut owner = None;
    let mut name = OsString::from("the caller");
    let path = if let Some(dir) = scratch {
        if user.is_some() {
            return Err(denied());
        }
        rights.give_up()?;
        spool::directory(Path::new(dir), uid)?;
        Path::new(dir).join("crontab")
    } else if mode == "dry-run" && user.is_none() {
        rights.give_up()?;
        PathBuf::new()
    } else {
        let Some((path, account)) = spool::account(user, uid) else {
            return Err(match user {
                Some(user) => bad(&format!(" user `{}' unknown", user.display())),
                None => bad("your UID isn't in the passwd file"),
            });
        };
        name = path.file_name().ok_or_else(denied)?.to_owned();
        allowed(uid, account, &name, |list| fs::read(list))?;
        owner = spool::installed()
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {}", spool::ROOT, bu_diag::file_error(&e))))?
            .map(|group| (account, group));
        path
    };
    let read = || match owner {
        Some((account, _)) => spool::read_personal(&path, account),
        None => spool::read(&path, if scratch.is_some() { uid } else { 0 }),
    };
    let none = || format!("no crontab for {}", name.display());
    let missing = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => plain(none()),
        _ => e,
    };
    match mode {
        "remove" => {
            fs::symlink_metadata(&path).map_err(missing)?;
            if question {
                let text = format!(
                    "crontab: really delete {}'s crontab? (y/n) ",
                    name.display()
                );
                if ask(&text, "Please enter Y or N: ")? != Some(true) {
                    return Ok(Done::Yes);
                }
            }
            let turn = match Turn::take(&path, owner) {
                // A table can go from a full disk, which has no room for this.
                Err(e) if matches!(e.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded) => None,
                turn => Some(turn?),
            };
            rights.settle()?;
            let removed = fs::remove_file(&path).map_err(missing);
            drop(turn);
            return removed.map(|()| Done::Yes);
        }
        "list" => {
            bu_sys::stdout().write_all(body(&read().map_err(missing)?))?;
            return Ok(Done::Yes);
        }
        _ => (),
    }
    let current = || match read() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        table => table.map(Some),
    };
    let mut known = None;
    if mode == "edit" {
        known = current()?;
        if known.is_none() {
            writeln!(bu_sys::messages(), "{} - using an empty one", none())?;
        }
    }
    let old = known.as_deref().map_or(FRESH, body).to_vec();
    // Only the installed spool needs privilege. The editor's exec inherits the
    // caller's effective IDs, which replace the saved IDs.
    let elevate = scratch.is_none() && mode != "dry-run";
    if elevate {
        rights.lower()?;
    } else {
        rights.give_up()?;
    }
    let data = if mode == "edit" {
        match edit(uid, &old, known.is_none(), saved)? {
            Edited::Same => {
                writeln!(bu_sys::messages(), "No modification made")?;
                return Ok(Done::Yes);
            }
            Edited::Left => return Ok(Done::Left),
            Edited::Table(data) => data,
        }
    } else {
        let file = p.operands.first().copied().unwrap_or(OsStr::new("-"));
        let data = if file == "-" {
            spool::bounded(io::stdin().lock())?
        } else {
            let open = File::open(file).and_then(spool::bounded);
            open.map_err(|e| plain(format!("{}: {}", file.display(), bu_diag::file_error(&e))))?
        };
        checked(&data, file)?;
        data
    };
    if mode == "dry-run" {
        writeln!(
            bu_sys::messages(),
            "The syntax of the crontab file was successfully checked."
        )?;
        return Ok(Done::Yes);
    }
    if elevate {
        rights.raise()?
    }
    loop {
        // One turn for the look and for what follows, or the second of two edits that end at once
        // would replace the first without a word.
        let turn = Turn::take(&path, owner)?;
        let now = if mode == "edit" { current()? } else { None };
        if now.is_none() || now == known {
            rights.settle()?;
            publish(&path, &data, owner)?;
            return Ok(Done::Yes);
        }
        // Nobody waits for the answer to a question.
        drop(turn);
        known = now;
        let text = format!(
            "crontab: another crontab for {} was installed meanwhile. Replace it? (y/n) ",
            name.display()
        );
        if ask(&text, "Please enter Y or N: ")? != Some(true) {
            return Ok(Done::Left);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_count_for_the_account_that_root_names() {
        let answer = |uid, account, name: &str, allow: Option<&str>, deny: Option<&str>| {
            let read = |path: &str| match if path == spool::ALLOW { allow } else { deny } {
                Some(list) => Ok(list.as_bytes().to_vec()),
                None => Err(io::ErrorKind::NotFound.into()),
            };
            allowed(uid, account, OsStr::new(name), read).is_ok()
        };
        for uid in [0, 1002] {
            assert!(answer(uid, 1002, "carol", Some("ann\ncarol\n"), Some("carol\n")));
            assert!(!answer(uid, 1002, "carol", Some("ann\n"), None));
            assert!(!answer(uid, 1002, "carol", None, Some("carol\n")));
            assert!(answer(uid, 1002, "carol", None, None));
        }
        assert!(answer(0, 0, "root", Some("ann\n"), Some("root\n")));
    }
    #[test]
    fn a_listing_leaves_out_the_installer_s_lines() {
        let head = "# DO NOT EDIT THIS FILE - edit the master and reinstall.\n# (/tmp/t installed on Thu Dec 24 01:29:02 2026)\n# (Cron version -- 3)\n";
        let table = "# mine\n* * * * * x\n";
        assert_eq!(body(format!("{head}{table}").as_bytes()), table.as_bytes());
        assert_eq!(body(table.as_bytes()), table.as_bytes());
        assert_eq!(body(b"# (x)\n"), b"# (x)\n");
    }
}
