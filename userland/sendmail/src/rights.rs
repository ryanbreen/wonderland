//! What a file or a program that a list names gets, with the rights of the user whom the list
//! belongs to, and the lists of the users themselves. Another process takes those rights for
//! good and does the work, so that nothing a user chooses is done with the rights of root.
use crate::{local, relay::Reply, saved::Saved};
use bu_sys::{
    accounts::{self, User},
    process,
    shell::{self, Fork},
};
use std::{
    cell::RefCell,
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Seek, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

/// The largest list of addresses.
const LIST: u64 = 1 << 20;
/// What the shell of the original finds without a PATH.
const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
/// How much of what a program says goes into the report.
const SAID: usize = 200;
/// How long the work for a user may take. The mail of all others waits meanwhile.
const LIMIT: Duration = Duration::from_secs(if cfg!(test) { 3 } else { 300 });
/// The users whose work took longer in this run of the queue, or who had a file locked. The rest
/// of their mail waits for the next one, or each message would hold up the others for as long
/// again.
/// One thread carries out all mail, and each test has a run of its own.
fn slow<T>(what: impl FnOnce(&mut BTreeSet<u32>) -> T) -> T {
    thread_local!(static SLOW: RefCell<BTreeSet<u32>> = const { RefCell::new(BTreeSet::new()) });
    SLOW.with_borrow_mut(what)
}

/// Why a list is not used.
pub enum Unread {
    /// It is not there, or it is not to be trusted.
    Never(String),
    /// It may be read later.
    Later(io::Error),
}
impl From<io::Error> for Unread {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => {
                Self::Never(bu_diag::file_error(&e))
            }
            _ => Self::Later(e),
        }
    }
}

/// A list of addresses, and what the system knows of its file.
pub struct List {
    pub text: Vec<u8>,
    /// Who decides what is in it.
    pub owner: u32,
    /// Others can change it too.
    pub shared: bool,
}

/// Whether this process can act as a user.
pub fn within_reach(uid: u32) -> bool {
    let (real, effective) = bu_sys::user_ids();
    effective == 0 || (real, effective) == (uid, uid)
}

/// The user of the files and programs that the aliases of the system name: mail on Debian.
pub fn usual() -> Option<User> {
    [&b"mail"[..], b"nobody"]
        .into_iter()
        .find_map(accounts::user)
        .filter(|user| user.uid != 0)
}

/// Whether the system lets this user start programs, as shells(5) has it.
pub fn has_shell(user: &User) -> bool {
    let shell = match &user.shell[..] {
        b"" => b"/bin/sh",
        shell => shell,
    };
    match fs::read("/etc/shells") {
        Ok(text) => text
            .split(|&b| b == b'\n')
            .any(|line| line.trim_ascii() == shell),
        Err(_) => matches!(shell, b"/bin/sh" | b"/bin/csh"),
    }
}

/// Do something as the user in another process. The number is what that process ends with,
/// and nothing if a signal ends it.
fn act(user: &User, what: impl FnOnce() -> u8) -> io::Result<Option<i32>> {
    let late = |text: &str| Err(io::Error::new(io::ErrorKind::TimedOut, text));
    if is_slow(user.uid) {
        return late(REST);
    }
    // The other process would write what is left here a second time.
    bu_sys::stdout().flush()?;
    let pid = match shell::fork()? {
        Fork::Parent(pid) => pid,
        // In a session of its own it cannot reach the terminal of root.
        Fork::Child => std::process::exit(match process::setsid().and(become_user(user)) {
            Ok(()) => i32::from(what()),
            Err(_) => TEMPORARY,
        }),
    };
    let start = Instant::now();
    let mut pause = Duration::from_millis(1);
    loop {
        match shell::wait(pid, false, false) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
            Ok(Some((_, status))) => return Ok(status.code()),
            Ok(None) if start.elapsed() < LIMIT => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(50));
            }
            Ok(None) => {
                hold(user.uid);
                bu_sys::kill_process_group(pid.unsigned_abs())?;
                while shell::wait(pid, true, false)
                    .is_err_and(|e| e.kind() == io::ErrorKind::Interrupted)
                {}
                return late(&format!("it took longer than {} seconds", LIMIT.as_secs()));
            }
        }
    }
}
const TEMPORARY: i32 = 75;
/// Why the rest of the mail of such a user waits.
pub const REST: &str = "the mail of this user took too long, and the rest of it waits";
pub fn is_slow(uid: u32) -> bool {
    slow(|users| users.contains(&uid))
}
/// Let the rest of a user's mail wait for the next run of the queue.
pub fn hold(uid: u32) {
    slow(|users| users.insert(uid));
}
/// Give everybody the full time again, in another run of the queue.
pub fn start_over() {
    slow(BTreeSet::clear);
}

pub fn become_user(user: &User) -> io::Result<()> {
    bu_sys::replace_umask(0o022);
    if bu_sys::user_ids().1 == 0 {
        process::take_account_groups(&user.name, user.gid, &user.group_ids())?;
        process::setresgid(user.gid, user.gid, user.gid)?;
        return process::setresuid(user.uid, user.uid, user.uid);
    }
    // The command can have a group that its caller has not.
    let gid = bu_sys::real_gid();
    process::setresgid(gid, gid, gid)
}

/// Who, besides root, can change what a path leads to.
#[derive(Debug, PartialEq, Eq)]
enum Keeper {
    Nobody,
    One(u32),
    Many,
}

/// Look at each folder on the way, and at each link. Whoever can write one of them can put
/// something else there, also a link to a file that only root can read, or one that says what
/// somebody else wrote.
fn keeper(path: &Path) -> Result<Keeper, Unread> {
    if !path.is_absolute() {
        return Err(Unread::Never("not an absolute path".into()));
    }
    let parts = |path: &Path| -> Vec<PathBuf> {
        let parts = path.components().rev();
        parts.map(|part| PathBuf::from(part.as_os_str())).collect()
    };
    let mut left = parts(path);
    let mut folder = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = left.pop() {
        match part.components().next() {
            Some(Component::Normal(_)) => {}
            Some(Component::ParentDir) => {
                folder.pop();
                continue;
            }
            Some(Component::RootDir) => {
                folder = "/".into();
                continue;
            }
            _ => continue,
        }
        let known = fs::symlink_metadata(&folder)?;
        let next = folder.join(part);
        let entry = || fs::symlink_metadata(&next);
        // In a folder with the sticky bit only the owner of an entry can put another there.
        let (sticky, open) = (known.mode() & 0o1000 != 0, known.mode() & 0o022);
        match (known.uid(), open) {
            (0, 0) => {}
            (owner, 0) => return Ok(Keeper::One(owner)),
            (0, _) if sticky => match entry()? {
                entry if entry.uid() != 0 => return Ok(Keeper::One(entry.uid())),
                entry if entry.is_file() && entry.nlink() != 1 => return Ok(Keeper::Many),
                _ => {}
            },
            (_, open) if open & 0o002 != 0 => {
                return Err(Unread::Never("World writable directory".into()));
            }
            _ => return Ok(Keeper::Many),
        }
        if !entry()?.is_symlink() {
            folder = next;
            continue;
        }
        links += 1;
        if links > 40 {
            return Err(Unread::Later(io::Error::other("too many symbolic links")));
        }
        left.extend(parts(&fs::read_link(&next)?));
    }
    Ok(Keeper::Nobody)
}

/// Read a list that the aliases of the system name, with the rights of whoever can change what
/// its path leads to. If those are several, it is read as nobody, and counts as shared.
pub fn list_of_system(path: &Path) -> Result<List, Unread> {
    let gone = || Unread::Never("whoever its folder belongs to has no account".into());
    match keeper(path)? {
        Keeper::Nobody => list(path, true),
        Keeper::One(uid) => {
            let user = accounts::user_by_id(uid).ok_or_else(gone)?;
            let list = list_of(&user, path, true)?;
            Ok(List {
                owner: uid,
                shared: list.shared || ![0, uid].contains(&list.owner),
                ..list
            })
        }
        Keeper::Many => {
            let user = accounts::user(b"nobody").ok_or_else(gone)?;
            Ok(List {
                shared: true,
                ..list_of(&user, path, true)?
            })
        }
    }
}

/// Read a list. A named pipe would hold up the queue, and a device can go on without an end.
fn list(path: &Path, link: bool) -> Result<List, Unread> {
    let mut flags = bu_sys::OpenFlags::NONBLOCK;
    if !link {
        // What the link of a user leads to can belong to somebody else.
        if fs::symlink_metadata(path)?.is_symlink() {
            return Err(Unread::Never("a symbolic link".into()));
        }
        flags = flags | bu_sys::OpenFlags::NOFOLLOW;
    }
    let mut options = OpenOptions::new();
    let file = options.read(true).custom_flags(flags as i32).open(path)?;
    let known = file.metadata()?;
    let wrong = if !known.is_file() {
        "not a plain file"
    } else if known.mode() & 0o002 != 0 {
        "World writable file"
    } else if known.len() > LIST {
        "larger than 1 MiB"
    } else {
        ""
    };
    if !wrong.is_empty() {
        return Err(Unread::Never(wrong.into()));
    }
    let mut text = Vec::new();
    file.take(LIST).read_to_end(&mut text)?;
    Ok(List {
        text,
        owner: known.uid(),
        shared: known.mode() & 0o020 != 0,
    })
}

/// Read a list that a user names, as that user. What the user may not read is no list. Without
/// the rights to act as the user, the caller reads it, and never with a group that the command
/// gave: the user can lead the way to what only that group may read.
pub fn list_of(user: &User, path: &Path, link: bool) -> Result<List, Unread> {
    let list = |path, link| {
        list(path, link).map_err(|e| match e {
            Unread::Later(e)
                if e.kind() == io::ErrorKind::PermissionDenied && within_reach(user.uid) =>
            {
                Unread::Never(bu_diag::file_error(&e))
            }
            e => e,
        })
    };
    if bu_sys::user_ids().1 != 0 && !crate::elevated() {
        return list(path, link);
    }
    // The first byte tells how it went, and what follows is the list, or why there is none.
    let mut found = nameless()?;
    let mut out = found.try_clone()?;
    let status = act(user, || {
        let answer = match list(path, link) {
            Ok(list) => {
                let head = [b'0' + u8::from(list.shared)];
                [&head[..], &list.owner.to_le_bytes(), &list.text].concat()
            }
            Err(Unread::Never(why)) => [b"n", why.as_bytes()].concat(),
            Err(Unread::Later(e)) => [b"l", bu_diag::file_error(&e).as_bytes()].concat(),
        };
        u8::from(out.write_all(&answer).is_err())
    })?;
    let mut answer = Vec::new();
    found.rewind()?;
    found.read_to_end(&mut answer)?;
    let shown = |text: &[u8]| String::from_utf8_lossy(text).into_owned();
    match &answer[..] {
        _ if status != Some(0) => Err(Unread::Later(io::Error::other("cannot be read now"))),
        [b'n', why @ ..] => Err(Unread::Never(shown(why))),
        [head @ (b'0' | b'1'), a, b, c, d, text @ ..] => Ok(List {
            text: text.to_vec(),
            owner: u32::from_le_bytes([*a, *b, *c, *d]),
            shared: *head == b'1',
        }),
        [_, why @ ..] => Err(Unread::Later(io::Error::other(shown(why)))),
        [] => Err(Unread::Later(io::Error::other("cannot be read now"))),
    }
}

/// The .forward files of a user. One of this host alone comes first.
fn forwards(home: &Path, host: &[u8]) -> [PathBuf; 2] {
    let short = host.split(|&b| b == b'.').next().unwrap_or_default();
    [&[b".forward.", short].concat()[..], b".forward"]
        .map(|name| home.join(OsStr::from_bytes(name)))
}

/// Whether the user may put files into this directory.
pub fn may_fill(user: &User, directory: &Path) -> io::Result<()> {
    // Write and search.
    let may = || bu_sys::check_access(directory.as_os_str().as_bytes(), 3).is_ok();
    if act(user, || u8::from(!may()))? == Some(0) {
        return Ok(());
    }
    let name = String::from_utf8_lossy(&user.name);
    Err(io::Error::other(format!("the user {name}, who receives mail, cannot write here")))
}

/// Refuse to act for a user who may have a .forward file that only somebody else can follow.
pub fn unforwarded(name: &[u8], host: &[u8]) -> Result<(), Reply> {
    let Some(user) = accounts::user(name) else {
        return Ok(());
    };
    if user.home.is_empty() || within_reach(user.uid) {
        return Ok(());
    }
    let paths = forwards(Path::new(OsStr::from_bytes(&user.home)), host);
    let none = |path: &PathBuf| match fs::symlink_metadata(path) {
        Ok(_) => false,
        Err(e) => matches!(
            e.kind(),
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
        ),
    };
    if paths.iter().all(none) {
        Ok(())
    } else {
        Err(denied(&user))
    }
}

/// What the .forward file of a user says, if there is one that counts.
pub fn forward(user: &User, host: &[u8]) -> io::Result<Option<(PathBuf, List)>> {
    if user.home.is_empty() || !within_reach(user.uid) {
        return Ok(None);
    }
    let home = Path::new(OsStr::from_bytes(&user.home));
    // Whoever may write the folder can put another file there.
    if fs::metadata(home).is_ok_and(|known| known.mode() & 0o002 != 0) {
        return Ok(None);
    }
    for path in forwards(home, host) {
        let there = fs::symlink_metadata(&path);
        if there.is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
            continue;
        }
        match list_of(user, &path, false) {
            Ok(list) if !list.shared && [0, user.uid].contains(&list.owner) => {
                return Ok(Some((path, list)));
            }
            Ok(_) | Err(Unread::Never(_)) => {}
            Err(Unread::Later(e)) => return Err(e),
        }
    }
    Ok(None)
}

/// A file that has no name.
fn nameless() -> io::Result<File> {
    Saved::new(false, |_| Ok(())).map(Saved::into_file)
}

fn denied(user: &User) -> Reply {
    let name = String::from_utf8_lossy(&user.name).into_owned();
    Reply::ours(451, &format!("4.3.0 This needs the rights of {name}"))
}
fn trouble(e: &io::Error) -> Reply {
    Reply::ours(451, &format!("4.3.0 {}", bu_diag::file_error(e)))
}

/// Add the message to a file, as the user.
pub fn append(user: &User, path: &[u8], sender: &[u8], message: &mut Saved) -> Result<(), Reply> {
    if !within_reach(user.uid) {
        return Err(denied(user));
    }
    let mut why = nameless().map_err(|e| trouble(&e))?;
    let mut said = why.try_clone().map_err(|e| trouble(&e))?;
    let file = Path::new(OsStr::from_bytes(path));
    let status = act(user, || match local::add(file, sender, message) {
        Ok(()) => 0,
        Err(e) => {
            let _ = said.write_all(bu_diag::file_error(&e).as_bytes());
            // A file that is locked or a disk that is full can be free later.
            let passes = matches!(
                e.kind(),
                io::ErrorKind::StorageFull
                    | io::ErrorKind::QuotaExceeded
                    | io::ErrorKind::Interrupted
            );
            if e.kind() == io::ErrorKind::WouldBlock {
                74
            } else if passes {
                75
            } else {
                73
            }
        }
    });
    let status = status.map_err(|e| trouble(&e))?;
    if status == Some(0) {
        return Ok(());
    }
    if status == Some(74) {
        // Whoever holds the lock has made this wait long enough.
        hold(user.uid);
    }
    let path = file.display();
    let text = tail(&mut why);
    Err(match status {
        Some(73) => Reply::ours(550, &format!("5.3.0 {path}: Cannot create output: {text}")),
        _ => Reply::ours(451, &format!("4.2.0 {path}: {text}")),
    })
}

/// Give the message to a command of the shell, as the user, in this folder.
pub fn run(
    user: &User,
    command: &[u8],
    folder: &Path,
    sender: &[u8],
    message: &mut Saved,
) -> Result<(), Reply> {
    if !within_reach(user.uid) {
        return Err(denied(user));
    }
    let mut output = nameless().map_err(|e| trouble(&e))?;
    let status = act(user, || {
        match start(command, folder, &output, sender, message) {
            Ok(status) => match status.code() {
                Some(code) => u8::try_from(code).unwrap_or(1),
                None => 75,
            },
            Err(_) => 71,
        }
    });
    let status = status.map_err(|e| trouble(&e))?;
    let (code, text) = match status {
        Some(0) => return Ok(()),
        // sysexits(3), with the words and the codes of the original.
        Some(64) => (500, "5.0.0 Command line usage error".into()),
        Some(65) => (501, "5.6.0 Data format error".into()),
        Some(66) => (550, "5.3.0 Cannot open input".into()),
        Some(67) => (550, "5.1.1 User unknown".into()),
        Some(68) => (550, "5.1.2 Host unknown".into()),
        Some(69) => (554, "5.0.0 Service unavailable".into()),
        Some(70) => (554, "5.3.0 Internal error".into()),
        Some(71) => (451, "4.0.0 Operating system error".into()),
        Some(72) => (554, "5.3.5 System file missing".into()),
        Some(73) => (550, "5.0.0 Cannot create output".into()),
        Some(74) => (451, "4.0.0 I/O error".into()),
        Some(75) | None => (451, "4.0.0 The program wants the message later".into()),
        Some(76) => (554, "5.5.0 Remote protocol error".into()),
        Some(77) => (550, "5.0.0 Insufficient permission".into()),
        Some(78) => (554, "5.3.5 Local configuration error".into()),
        Some(n) => (554, format!("5.3.0 unknown mailer error {n}")),
    };
    let said = tail(&mut output);
    let said = if said.is_empty() {
        said
    } else {
        format!(": {said}")
    };
    let command = String::from_utf8_lossy(command);
    Err(Reply::ours(code, &format!("{text} from |{command}{said}")))
}

fn start(
    command: &[u8],
    folder: &Path,
    output: &File,
    sender: &[u8],
    message: &mut Saved,
) -> io::Result<std::process::ExitStatus> {
    use bu_sys::signal;
    let usual = signal::Sigaction::default_action();
    signal::sigaction(signal::SIGXFSZ, Some(&usual), None)?;
    std::env::set_current_dir(folder).or_else(|_| std::env::set_current_dir("/"))?;
    let mut first = Vec::new();
    local::envelope_line(&mut first, sender)?;
    let mut shell = Command::new("/bin/sh");
    shell
        .arg("-c")
        .arg(OsStr::from_bytes(command))
        .env_clear()
        .env("AGENT", "sendmail")
        .env("PATH", PATH)
        .stdin(Stdio::piped())
        .stdout(output.try_clone()?)
        .stderr(output.try_clone()?);
    let mut child = shell.spawn()?;
    if let Some(mut input) = child.stdin.take() {
        if let Err(e) = feed(&mut input, &first, message) {
            // A program that sees the end now would take a part for the whole. This process is
            // the first of the group, and ends with it.
            let mut output = output;
            let _ = write!(output, "the message: {}", bu_diag::file_error(&e));
            bu_sys::kill_process_group(std::process::id())?;
            return Err(e);
        }
    }
    child.wait()
}

/// Give a program all of the message. It can end before it has read everything, and then its
/// status tells how it went.
fn feed(input: &mut dyn Write, first: &[u8], message: &mut Saved) -> io::Result<()> {
    let mut text = first.chain(message.text()?);
    loop {
        let part = text.fill_buf()?;
        let count = part.len();
        match input.write_all(part) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => return Ok(()),
            written => written?,
        }
        if count == 0 {
            return Ok(());
        }
        text.consume(count);
    }
}

/// The end of what a program said, in one line.
fn tail(output: &mut File) -> String {
    let mut text = Vec::new();
    let end = output.seek(io::SeekFrom::End(0)).unwrap_or(0);
    let start = end.saturating_sub(SAID as u64);
    let read = output
        .seek(io::SeekFrom::Start(start))
        .and_then(|_| output.read_to_end(&mut text));
    if read.is_err() {
        return String::new();
    }
    let words = text.split(u8::is_ascii_whitespace);
    let words: Vec<_> = words.filter(|w| !w.is_empty()).collect();
    String::from_utf8_lossy(&words.join(&b' ')).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    /// This process can act as its own user, which is enough to see what each of them does.
    #[test]
    fn files_and_programs_get_the_message() {
        let user = accounts::user_by_id(bu_sys::user_ids().1).unwrap();
        let folder = std::env::temp_dir().join(format!("sendmail-rights-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let mut message = Saved::new(false, |out| out.write_all(b"Subject: s\n\nbody\n")).unwrap();
        let mut run = |command: &str| {
            let done = super::run(&user, command.as_bytes(), &folder, b"me", &mut message);
            done.map_err(|reply| reply.to_string())
        };
        assert_eq!(run("cat > got; pwd -P > where"), Ok(()));
        let got = fs::read_to_string(folder.join("got")).unwrap();
        assert!(got.starts_with("From me "), "{got}");
        assert!(got.ends_with("\nSubject: s\n\nbody\n"), "{got}");
        let place = fs::canonicalize(&folder).unwrap();
        let shown = fs::read_to_string(folder.join("where")).unwrap();
        assert_eq!(Path::new(shown.trim_end()), place);
        // A program that reads nothing has the message all the same.
        assert_eq!(run("exit 0"), Ok(()));
        let why = "550 5.1.1 User unknown from |echo who; exit 67: who";
        assert_eq!(run("echo who; exit 67"), Err(why.into()));
        assert!(run("kill -9 $$").unwrap_err().starts_with("451 "));
        assert_eq!(run("! : < /dev/tty"), Ok(()));

        let mut append = |path: &Path| {
            let done = super::append(&user, path.as_os_str().as_bytes(), b"me", &mut message);
            done.map_err(|reply| reply.code)
        };
        let file = folder.join("file");
        assert_eq!((append(&file), append(&file)), (Ok(()), Ok(())));
        let text = fs::read_to_string(&file).unwrap();
        assert_eq!(
            text.matches("\nSubject: s\n\nbody\n\n").count(),
            2,
            "{text}"
        );
        fs::set_permissions(&file, Permissions::from_mode(0o700)).unwrap();
        assert_eq!(append(&file), Err(550));
        assert_eq!(append(&folder.join("no/file")), Err(550));

        // A program that gets a part must not end well, and what it does then does not count.
        let run = |command: &str, message: &mut Saved| {
            let done = super::run(&user, command.as_bytes(), &folder, b"me", message);
            done.map_err(|reply| reply.to_string()).unwrap_err()
        };
        let part = File::create(folder.join("part")).unwrap();
        let why = run("cat > all; mv all done", &mut Saved::broken(part));
        assert!(why.starts_with("451 "), "{why}");
        assert!(!folder.join("done").exists());

        // One that never ends holds up the mail of its user, and nobody else's for long.
        let mut message = Saved::from(&[b'x'; 1 << 20]).unwrap();
        let start = Instant::now();
        for text in [
            "451 4.3.0 it took longer",
            "451 4.3.0 the mail of this user",
        ] {
            let why = run("sleep 60; touch done", &mut message);
            assert!(why.starts_with(text), "{why}");
        }
        assert!(start.elapsed() < LIMIT * 5);
        start_over();
        assert!(run("exit 67", &mut message).starts_with("550 "));
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A list of the system is read with the rights of whoever can lead its path elsewhere.
    #[test]
    fn a_path_has_a_keeper() {
        use std::os::unix::fs::symlink;
        let me = bu_sys::user_ids().1;
        let folder = std::env::temp_dir().join(format!("sendmail-way-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let of = |path: &Path| keeper(path).map_err(|_| ());
        assert_eq!(of(Path::new("/etc/passwd")), Ok(Keeper::Nobody));
        assert_eq!(of(Path::new("/etc/../etc/./passwd")), Ok(Keeper::Nobody));
        assert_eq!(of(Path::new("etc/passwd")), Err(()));
        let link = folder.join("link");
        symlink("/etc/passwd", &link).unwrap();
        if me != 0 {
            // It leads to a file of root, and its owner says where it leads.
            assert_eq!(of(&link), Ok(Keeper::One(me)));
        }
        fs::write(folder.join("list"), "x@example.invalid\n").unwrap();
        let list = list_of_system(&folder.join("list"))
            .map_err(|_| ())
            .unwrap();
        assert_eq!((list.owner, list.shared), (me, false));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn only_the_own_forward_file_counts() {
        let mut user = accounts::user_by_id(bu_sys::user_ids().1).unwrap();
        let folder = std::env::temp_dir().join(format!("sendmail-home-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        user.home = folder.as_os_str().as_bytes().to_vec();
        let file = folder.join(".forward");
        let look = || {
            forward(&user, b"here.example")
                .unwrap()
                .map(|(path, _)| path)
        };
        assert_eq!(look(), None);
        fs::write(&file, "x@example.invalid\n").unwrap();
        for (mode, counts) in [(0o644, true), (0o664, false), (0o646, false)] {
            fs::set_permissions(&file, Permissions::from_mode(mode)).unwrap();
            assert_eq!(look().is_some(), counts, "{mode:o}");
        }
        let first = folder.join(".forward.here");
        std::os::unix::fs::symlink(&file, &first).unwrap();
        fs::set_permissions(&file, Permissions::from_mode(0o600)).unwrap();
        assert_eq!(look(), Some(file.clone()));
        fs::remove_file(&first).unwrap();
        fs::copy(&file, &first).unwrap();
        assert_eq!(look(), Some(first));
        fs::remove_dir_all(&folder).unwrap();
    }
}
