//! pam_namespace(8) and namespace.conf(5): a session with mounts of its own, in which each user
//! has another folder in the place of one like /tmp.
//!
//! A folder on the way can belong to somebody who changes it meanwhile. So each step goes from an
//! open folder to the next one, and what was looked at is what is mounted. A link counts only
//! where nobody but root can put one.
use super::*;
use bu_hash::{Digest, Md5};
use bu_sys::{disk::attach, namespace, unmount, Entry};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::{fd::AsRawFd, unix::ffi::OsStringExt, unix::fs::PermissionsExt, unix::process::ExitStatusExt},
    process::{Command, Stdio},
    time::Duration,
};

const FILE: &str = "/etc/security/namespace.conf";
const FOLDER: &str = "/etc/security/namespace.d";
const SCRIPT: &str = "/etc/security/namespace.init";
/// How many links one path may have, as in Linux.
const LINKS: usize = 40;
/// How long the removal of a folder may take, in which a program can go on making files.
const REMOVAL: Duration = Duration::from_secs(10);

/// Flags of mount(2), and the one of umount2(2) that keeps to the path without links.
const NO_SUID: u64 = 2;
const NO_DEVICES: u64 = 4;
const NO_EXEC: u64 = 8;
const BIND: u64 = 1 << 12;
const RECURSIVE: u64 = 1 << 14;
const PRIVATE: u64 = 1 << 18;
const SLAVE: u64 = 1 << 19;
const NO_FOLLOW: u32 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Method {
    /// A folder of the user, which stays. `named` is false when all users would share it by a
    /// context that the system does not have.
    User { named: bool },
    /// A new folder for the time of the session.
    Fresh,
    Memory,
}
/// What fills a new folder.
#[derive(Debug, PartialEq, Eq)]
enum Script {
    Usual,
    Own(PathBuf),
    None,
}
/// A line of the file, for one user.
#[derive(Debug, PartialEq, Eq)]
struct Rule {
    folder: PathBuf,
    /// The same folder for the user who asks, whose session can have it already.
    before: PathBuf,
    prefix: Vec<u8>,
    method: Method,
    /// The mode, the user, and the group of a folder that is to be made if it is not there.
    makes: Option<(Option<u32>, u32, u32)>,
    script: Script,
    /// The options of a tmpfs(5).
    options: Vec<u8>,
    /// For the user, and for the one who asks.
    holds: [bool; 2],
}

/// The words of a line, at most `count` of them.
fn words(line: &[u8], count: usize) -> Vec<Vec<u8>> {
    let mut rest = line.split(|b| *b == b'#').next().unwrap_or_default().iter().copied().peekable();
    let is_space = |b: &u8| b.is_ascii_whitespace() || *b == 0x0b;
    let mut found = Vec::new();
    while found.len() < count {
        while rest.next_if(is_space).is_some() {}
        if rest.peek().is_none() {
            break;
        }
        let mut word = Vec::new();
        while let Some(byte) = rest.next_if(|b| !is_space(b)) {
            match byte {
                b'"' => word.extend(rest.by_ref().take_while(|b| *b != b'"')),
                b'\\' => word.push(match rest.next() {
                    Some(b'b') => 8,
                    Some(b'n') => b'\n',
                    Some(b't') => b'\t',
                    Some(other) => other,
                    None => b'\\',
                }),
                _ => word.push(byte),
            }
        }
        found.push(word);
    }
    found
}

/// Put the home and the name of the user into a path.
fn expand(text: &[u8], user: &User) -> Vec<u8> {
    let (mut path, mut rest) = (Vec::new(), text);
    while let Some((first, more)) = rest.split_first() {
        rest = if let Some(more) = rest.strip_prefix(b"$HOME") {
            path.extend(&user.home);
            more
        } else if let Some(more) = rest.strip_prefix(b"$USER") {
            path.extend(&user.name);
            more
        } else {
            path.push(*first);
            more
        };
    }
    path
}
fn whole_path(path: &[u8]) -> Result<(), String> {
    if !path.starts_with(b"/") {
        return Err("a path has to begin with /".into());
    }
    if path.windows(2).any(|two| two == b"..") || path.contains(&0) {
        return Err("a path must not have .. in it".into());
    }
    Ok(())
}

/// `create=MODE,USER,GROUP`. The mode is in octal digits.
fn makes(text: &[u8], user: &User) -> Result<(Option<u32>, u32, u32), String> {
    let mut parts = text.split(|b| *b == b',');
    let [mode, owner, group] = [(); 3].map(|()| parts.next().filter(|part| !part.is_empty()));
    if parts.next().is_some() {
        return Err("create= takes a mode, a user, and a group".into());
    }
    let octal = |text: &[u8]| {
        let is_octal = text.iter().all(|b| (b'0'..=b'7').contains(b));
        let mode = std::str::from_utf8(text).ok().filter(|_| is_octal).and_then(|text| u32::from_str_radix(text, 8).ok());
        mode.filter(|mode| *mode <= 0o7777).ok_or_else(|| format!("{} is no mode", text.escape_ascii()))
    };
    let nobody = |what: &str, name: &[u8]| format!("there is no {what} {}", name.escape_ascii());
    let (mut uid, mut gid) = (user.uid, user.gid);
    if let Some(name) = owner {
        let owner = database::find_user(name).ok().flatten().ok_or_else(|| nobody("user", name))?;
        (uid, gid) = (owner.uid, owner.gid);
    }
    if let Some(name) = group {
        gid = database::find_group(name).ok().flatten().ok_or_else(|| nobody("group", name))?.gid;
    }
    Ok((mode.map(octal).transpose()?, uid, gid))
}

/// Read a line. One without words is none, and `notes` gets what does not matter.
fn rule(line: &[u8], user: &User, before: &User, notes: &mut Vec<String>) -> Result<Option<Rule>, String> {
    let mut words = words(line, 4).into_iter();
    let Some(folder) = words.next() else {
        return Ok(None);
    };
    let prefix = words.next().ok_or("it does not say where the folders of the users are")?;
    let method = words.next().ok_or("it has no method")?;
    let list = words.next();
    let [folder, before_it] = [user, before].map(|user| expand(&folder, user));
    let prefix = expand(&prefix, user);
    whole_path(&folder)?;
    whole_path(&before_it)?;
    let mut flags = method.split(|b| *b == b':');
    let kind = flags.next().unwrap_or_default();
    let mut method = match kind {
        b"user" | b"level" | b"context" => Method::User { named: true },
        b"tmpdir" => Method::Fresh,
        b"tmpfs" => Method::Memory,
        other => return Err(format!("there is no method {}", other.escape_ascii())),
    };
    if method != Method::Memory {
        whole_path(&prefix)?;
    }
    let mut found = Rule {
        folder: OsString::from_vec(folder).into(),
        before: OsString::from_vec(before_it).into(),
        prefix,
        method,
        makes: None,
        script: Script::Usual,
        options: Vec::new(),
        holds: [true; 2],
    };
    for flag in flags.filter(|flag| !flag.is_empty()) {
        let (name, value) = match flag.iter().position(|b| *b == b'=') {
            Some(at) => (&flag[..at], &flag[at + 1..]),
            None => (flag, &b""[..]),
        };
        match name {
            b"create" => found.makes = Some(makes(value, user)?),
            b"noinit" => found.script = Script::None,
            b"iscript" if found.script == Script::None || value.is_empty() => {}
            b"iscript" => found.script = Script::Own(Path::new(FOLDER).join(OsStr::from_bytes(value))),
            // Without contexts, there is nothing by which those who share it differ from others.
            b"shared" if kind == b"level" || kind == b"context" => method = Method::User { named: false },
            b"shared" => {}
            b"mntopts" if method == Method::Memory => found.options = value.to_vec(),
            b"mntopts" => notes.push("mntopts= is for tmpfs alone".into()),
            other => notes.push(format!("there is no flag {}", other.escape_ascii())),
        }
    }
    found.method = method;
    if let Some(list) = list {
        // With ~ it is for those users alone, and otherwise for everybody else.
        let (is_for, names) = match list.strip_prefix(b"~") {
            Some(names) => (true, names),
            None => (false, &list[..]),
        };
        let mut listed = [false; 2];
        for name in names.split(|b| *b == b',') {
            match database::find_user(name) {
                Ok(Some(one)) => {
                    listed[0] |= one.uid == user.uid;
                    listed[1] |= one.uid == before.uid;
                }
                Ok(None) => notes.push(format!("there is no user {}", name.escape_ascii())),
                Err(error) => return Err(why(&name.escape_ascii().to_string(), &error)),
            }
        }
        found.holds = listed.map(|is_listed| is_listed == is_for);
    }
    Ok(Some(found))
}

/// An open folder, and its path without links.
struct Place {
    dir: File,
    path: PathBuf,
}
impl Place {
    fn root() -> io::Result<Self> {
        Ok(Self { dir: Entry { parent: None, name: Path::new("/") }.pin_directory()?, path: "/".into() })
    }
    fn entry<'a>(&'a self, name: &'a OsStr) -> Entry<'a> {
        Entry { parent: Some(&self.dir), name: Path::new(name) }
    }
    /// Go to a folder. In one that somebody else than root can change, no link leads further.
    fn find(path: &Path) -> io::Result<Self> {
        let parts = |path: &[u8]| {
            let parts = path.split(|b| *b == b'/').filter(|part| !part.is_empty() && *part != b".");
            parts.rev().map(|part| OsString::from_vec(part.to_vec())).collect::<Vec<_>>()
        };
        let (mut place, mut rest, mut links) = (Self::root()?, parts(path.as_os_str().as_bytes()), 0);
        while let Some(name) = rest.pop() {
            let entry = place.entry(&name);
            if !entry.status()?.is_symlink() {
                let dir = entry.pin_directory_nofollow()?;
                if name == ".." { place.path.pop() } else { place.path.push(&name); true };
                place.dir = dir;
                continue;
            }
            let about = place.dir.metadata()?;
            links += 1;
            if about.uid() != 0 || about.mode() & 0o022 != 0 || links > LINKS {
                return Err(io::Error::other(format!("the link {} leads nowhere", place.path.join(&name).display())));
            }
            let target = entry.read_link(4096)?;
            if target.starts_with(b"/") {
                place = Self::root()?;
            }
            rest.extend(parts(&target));
        }
        Ok(place)
    }
    /// The path by which mount(2) gets to this folder, whatever happens to its name.
    fn handle(&self) -> OsString {
        handle(&self.dir)
    }
}
fn handle(dir: &File) -> OsString {
    format!("/proc/self/fd/{}", dir.as_raw_fd()).into()
}
/// A path without its last name, and that name. The path may not have one.
fn split(path: &[u8]) -> (&Path, &OsStr) {
    let end = path.iter().rposition(|b| *b == b'/').map_or(0, |at| at + 1);
    (Path::new(OsStr::from_bytes(&path[..end])), OsStr::from_bytes(&path[end..]))
}

/// What the end of the session has to undo.
#[derive(Default)]
struct Undo {
    mounted: Vec<PathBuf>,
    /// Folders for the time of the session. The folder that has one is open since then, because a
    /// mount of the session can lie over its path.
    fresh: Vec<(Place, OsString)>,
}
impl Undo {
    fn unmount(&mut self, call: &Call) {
        while let Some(path) = self.mounted.pop() {
            if let Err(error) = unmount(path.as_os_str(), NO_FOLLOW) {
                call.log(ERROR, &why(&path.display().to_string(), &error));
            }
        }
    }
    fn remove(&mut self, call: &Call) {
        while let Some((parent, name)) = self.fresh.pop() {
            if !rm::removal::within(REMOVAL, &parent.dir, &name) {
                call.log(ERROR, &format!("{}: something is left of it", parent.path.join(name).display()));
            }
        }
    }
}

struct Setup<'a, 'b> {
    call: &'a Call<'b>,
    user: &'a User,
    is_free: bool,
    is_hashed: bool,
    undo: Undo,
}
impl Setup<'_, '_> {
    /// Mount the folder of one rule.
    fn mount(&mut self, rule: &Rule) -> Result<(), String> {
        let shown = rule.folder.display();
        let failed = |error: io::Error| format!("{shown}: {}", bu_diag::file_error(&error));
        let place = self.folder(rule).map_err(failed)?;
        let (instance, is_new) = match rule.method {
            Method::User { named: false } => return Ok(()),
            Method::Memory => {
                memory(&place, &rule.options).map_err(failed)?;
                (PathBuf::from("tmpfs"), true)
            }
            Method::User { .. } | Method::Fresh => {
                let (path, dir, is_new) = self.instance(rule, &place)?;
                attach(&handle(&dir), &place.handle(), OsStr::new("none"), BIND, OsStr::new("")).map_err(failed)?;
                (path, is_new)
            }
        };
        self.undo.mounted.push(place.path);
        let script = match &rule.script {
            Script::None => return Ok(()),
            Script::Usual => Path::new(SCRIPT),
            Script::Own(path) => path,
        };
        self.fill(script, &rule.folder, &instance, is_new)
    }
    /// The folder that gets another one in its place, which is made if the rule says so.
    fn folder(&self, rule: &Rule) -> io::Result<Place> {
        let found = Place::find(&rule.folder);
        let is_missing = match &found {
            Ok(place) => is_bare(&place.dir.metadata()?, &[0]),
            Err(error) => error.kind() == io::ErrorKind::NotFound,
        };
        let Some((mode, uid, gid)) = rule.makes.filter(|_| is_missing) else {
            return found;
        };
        let above = Place::find(rule.folder.parent().unwrap_or(Path::new("/")))?;
        let name = rule.folder.file_name().unwrap_or_default();
        let mask = bu_sys::replace_umask(0o077);
        bu_sys::replace_umask(mask);
        let (dir, _) = make(&above.entry(name), mode.unwrap_or(0o777 & !mask), uid, gid)?;
        Ok(Place { dir, path: above.path.join(name) })
    }
    /// The folder of the user, or a new one, and whether it was made just now.
    fn instance(&mut self, rule: &Rule, place: &Place) -> Result<(PathBuf, File, bool), String> {
        let (above, start) = split(&rule.prefix);
        let failed = |error: io::Error| why(&above.display().to_string(), &error);
        let parent = match Place::find(above) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let whole = above.as_os_str().as_bytes();
                let (higher, name) = split(whole.strip_suffix(b"/").unwrap_or(whole));
                make(&Place::find(higher).map_err(failed)?.entry(name), 0, 0, 0).map_err(failed)?;
                Place::find(above)
            }
            found => found,
        };
        let parent = parent.map_err(failed)?;
        let about = parent.dir.metadata().map_err(failed)?;
        if !self.is_free && (about.uid() != 0 || about.mode() & 0o777 != 0) {
            return Err(format!("{}: it has to be root's, with the mode 000", above.display()));
        }
        let about = place.dir.metadata().map_err(failed)?;
        let own = (about.mode() & 0o7777, about.uid(), about.gid());
        let mut name = start.as_bytes().to_vec();
        if rule.method == Method::Fresh {
            let mut bytes = [0; 12];
            if bu_sys::random_bytes(&mut bytes).map_err(failed)? != bytes.len() {
                return Err("there are no random numbers".into());
            }
            name.extend(bytes.iter().map(|byte| b"abcdefghijklmnopqrstuvwxyz234567"[usize::from(byte % 32)]));
        } else if self.is_hashed {
            let mut hash = Md5::new();
            hash.update(&self.user.name);
            name.extend(hash.digest().iter().flat_map(|byte| format!("{byte:02x}").into_bytes()));
        } else {
            name.extend(&self.user.name);
        }
        if name.contains(&b'/') || name == b"." || name == b".." {
            return Err("the name of the user is no name of a folder".into());
        }
        let name = OsString::from_vec(name);
        let path = above.join(&name);
        let failed = |error: io::Error| why(&path.display().to_string(), &error);
        let (dir, is_new) = make(&parent.entry(&name), own.0, own.1, own.2).map_err(failed)?;
        if rule.method == Method::Fresh {
            if !is_new {
                return Err(failed(io::ErrorKind::AlreadyExists.into()));
            }
            self.undo.fresh.push((parent, name));
        }
        Ok((path, dir, is_new))
    }
    /// Run the script for a folder, if there is one.
    fn fill(&self, script: &Path, folder: &Path, instance: &Path, is_new: bool) -> Result<(), String> {
        let shown = script.display().to_string();
        let about = match script.metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            about => about.map_err(|error| why(&shown, &error))?,
        };
        if about.uid() != 0 || about.mode() & 0o022 != 0 || about.mode() & 0o111 == 0 || !about.is_file() {
            return Err(format!("{shown}: it has to be a program that only root can change"));
        }
        let mut command = Command::new(script);
        command.arg(folder).arg(instance).arg(if is_new { "1" } else { "0" }).arg(OsStr::from_bytes(&self.user.name));
        command.env_clear().env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // The program that opens the session may have been started by another user.
        bu_sys::process::run_as(&mut command, 0, 0);
        let said = match command.status() {
            Ok(status) if status.signal().is_some() => return Err(format!("{shown}: {status}")),
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => status.to_string(),
            Err(error) => bu_diag::file_error(&error).to_string(),
        };
        self.call.log(ERROR, &format!("{shown}: {said}"));
        Ok(())
    }
}

/// Whether a folder is as `make` has it first: nobody can use it, and it is root's or already that of
/// the user it is for. The bit for the group comes from the folder above.
fn is_bare(about: &std::fs::Metadata, owners: &[u32]) -> bool {
    about.is_dir() && about.mode() & 0o5777 == 0 && owners.contains(&about.uid())
}
/// Make a folder that nobody but root gets into before it has its owner and mode, or finish one that
/// a session has only begun to make. The answer is the folder, and whether it is new. One that is
/// there already stays as it is.
///
/// The folder above it can be somebody's who puts another one in its place meanwhile. So only one
/// that is open, bare, and empty is given away.
fn make(entry: &Entry, mode: u32, uid: u32, gid: u32) -> io::Result<(File, bool)> {
    let is_made = match entry.create_directory(0) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        made => made.map(|()| true)?,
    };
    if !is_made {
        let dir = entry.pin_directory_nofollow()?;
        if !is_bare(&dir.metadata()?, &[bu_sys::user_ids().1, uid]) {
            return Ok((dir, false));
        }
    }
    let done = entry.open_directory().and_then(|dir| {
        let is_ours = is_bare(&dir.metadata()?, &[bu_sys::user_ids().1, uid]) && bu_sys::children(&dir)?.is_empty();
        if !is_ours && is_made {
            return Err(io::Error::other("another folder has come in its place"));
        }
        if is_ours {
            std::os::unix::fs::fchown(&dir, Some(uid), Some(gid))?;
            dir.set_permissions(std::fs::Permissions::from_mode(mode))?;
        }
        Ok((dir, is_ours))
    });
    if done.is_err() && is_made {
        let _ = entry.remove(true);
    }
    done
}

/// Mount a tmpfs(5). Some of its options are flags of the mount.
fn memory(place: &Place, options: &[u8]) -> io::Result<()> {
    let mut flags = 0;
    let mut left: Vec<&[u8]> = Vec::new();
    for option in options.split(|b| *b == b',').filter(|option| !option.is_empty()) {
        match option {
            b"nosuid" => flags |= NO_SUID,
            b"nodev" => flags |= NO_DEVICES,
            b"noexec" => flags |= NO_EXEC,
            _ => left.push(option),
        }
    }
    let tmpfs = OsStr::new("tmpfs");
    attach(tmpfs, &place.handle(), tmpfs, flags, OsStr::from_bytes(&left.join(&b","[..])))
}

/// What the call kept for the end.
const KEPT: &str = "mounts of the session";

/// Read all files. A line with an error counts only if the rule of the module does not pass over it.
fn rules_of(call: &Call, user: &User, before: &User) -> Result<Vec<Rule>, String> {
    let files = drop_ins(FOLDER).map_err(|error| why(FOLDER, &error))?;
    let hidden = |path: &PathBuf| path.file_name().is_some_and(|name| name.as_bytes().starts_with(b"."));
    let files = files.into_iter().filter(|path| !hidden(path));
    let mut found = Vec::new();
    for path in [PathBuf::from(FILE)].into_iter().chain(files) {
        let shown = path.display();
        let text = rules::bytes(&path).map_err(|error| why(&shown.to_string(), &error))?;
        let text = text.ok_or_else(|| format!("{shown}: it is not there"))?;
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            let mut notes = Vec::new();
            let place = format!("{shown}, line {}", at + 1);
            let read = rule(line, user, before, &mut notes);
            for note in notes {
                call.log(ERROR, &format!("{place}: {note}"));
            }
            match read {
                Ok(rule) => found.extend(rule),
                Err(error) if call.has("ignore_config_error") => call.log(ERROR, &format!("{place}: {error}")),
                Err(error) => return Err(format!("{place}: {error}")),
            }
        }
    }
    Ok(found)
}

pub fn open(call: &mut Call) -> Code {
    let user = match user(call) {
        Ok(user) => user,
        Err(code) => return code,
    };
    let before = match call.item(Item::RemoteUser) {
        Some(name) => account(call, name),
        None => caller(call),
    };
    let Some(before) = before else {
        call.log(ERROR, "nobody knows the user who asks");
        return Code::UserUnknown;
    };
    let mut undo = Undo::default();
    let done = begin(call, &user, &before, &mut undo);
    if let Err(error) = done {
        call.log(ERROR, &error);
        undo.unmount(call);
        undo.remove(call);
        return Code::SessionErr;
    }
    let mut kept = call.pam.take_kept::<Undo>(KEPT).unwrap_or_default();
    kept.mounted.append(&mut undo.mounted);
    kept.fresh.append(&mut undo.fresh);
    call.pam.keep(KEPT, kept);
    Code::Success
}
fn begin(call: &Call, user: &User, before: &User, undo: &mut Undo) -> Result<(), String> {
    if call.has("require_selinux") {
        return Err("require_selinux: this module does not work with SELinux".into());
    }
    let rules = rules_of(call, user, before)?;
    let (undoes, only) = (call.has("unmnt_remnt") || call.has("unmnt_only"), call.has("unmnt_only"));
    if !rules.iter().any(|rule| rule.holds[0] || undoes && rule.holds[1]) {
        return Ok(());
    }
    let own_mounts = |error: io::Error| format!("no mounts of its own: {}", bu_diag::file_error(&error));
    namespace::unshare(namespace::NEWNS).map_err(own_mounts)?;
    // What this session mounts must show up nowhere else. What the system mounts later is seen
    // here too, unless the rule says that nothing is.
    let (none, kind) = (OsStr::new("none"), if call.has("mount_private") { PRIVATE } else { SLAVE });
    attach(none, OsStr::new("/"), none, RECURSIVE | kind, OsStr::new("")).map_err(own_mounts)?;
    if undoes {
        for rule in rules.iter().rev().filter(|rule| rule.holds[1]) {
            let place = Place::find(&rule.before).map(|place| place.path);
            // Nothing is mounted there when the session before this one had none of its own.
            match place.and_then(|path| unmount(path.as_os_str(), NO_FOLLOW)) {
                Err(error) if error.kind() != io::ErrorKind::InvalidInput => {
                    call.log(ERROR, &why(&rule.before.display().to_string(), &error));
                }
                _ => {}
            }
        }
    }
    if only {
        return Ok(());
    }
    let (is_free, is_hashed) = (call.has("ignore_instance_parent_mode"), call.has("gen_hash"));
    let mut setup = Setup { call, user, is_free, is_hashed, undo: Undo::default() };
    let done = rules.iter().filter(|rule| rule.holds[0]).try_for_each(|rule| setup.mount(rule));
    *undo = setup.undo;
    done
}

/// The mounts go with the last process of the session, or here, if the rule says so.
pub fn close(call: &mut Call) -> Code {
    if let Some(mut undo) = call.pam.take_kept::<Undo>(KEPT) {
        if call.has("unmount_on_close") {
            undo.unmount(call);
        }
        undo.remove(call);
    }
    Code::Success
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, uid: u32) -> User {
        let home = format!("/home/{name}").into_bytes();
        User { name: name.into(), uid, gid: uid, gecos: Vec::new(), home, shell: Vec::new() }
    }

    #[test]
    fn a_line_has_words_with_quotes_and_escapes() {
        let read = |line: &str| words(line.as_bytes(), 4).iter().map(|word| word.escape_ascii().to_string()).collect::<Vec<_>>();
        assert_eq!(read("\t/a  /b/ user # x"), ["/a", "/b/", "user"]);
        assert_eq!(read(r#""/a b"c /d\ e \t\x "\q"#), ["/a bc", "/d e", r"\tx", r"\\q"]);
        assert_eq!(read(r#"a"" "" b\"#), ["a", "", r"b\\"]);
        assert_eq!(read("a b c d e").len(), 4);
    }

    #[test]
    fn a_damaged_line_leads_to_no_other_place() {
        let good = br#"$HOME/x "/inst/$USER-" tmpfs:create=0700,,:iscript=a:mntopts=size=1M ~"#;
        let (user, before) = (person("ann", 5000), person("bob", 5001));
        bu_damage::run("namespace", 5_000, 1 << 22, &[good.to_vec()], |bytes| {
            let mut notes = Vec::new();
            if let Ok(Some(rule)) = rule(bytes, &user, &before, &mut notes) {
                for path in [&rule.folder, &rule.before] {
                    let mut parts = path.components();
                    assert!(path.is_absolute() && !parts.any(|part| part == std::path::Component::ParentDir));
                }
            }
        });
    }

    #[test]
    fn only_a_folder_that_is_ours_is_given_away() {
        // Nobody else opens a folder without a mode.
        if bu_sys::user_ids().1 != 0 {
            return;
        }
        let top = std::env::temp_dir().canonicalize().unwrap().join(format!("namespace-made-{}", std::process::id()));
        std::fs::create_dir(&top).unwrap();
        let place = Place::find(&top).unwrap();
        let own = top.metadata().unwrap();
        let mode = |name: &str| top.join(name).metadata().unwrap().mode() & 0o7777;
        let make = |name: &str| super::make(&place.entry(OsStr::new(name)), 0o751, own.uid(), own.gid()).map(|(_, is_new)| is_new);
        assert!(make("new").unwrap() && mode("new") == 0o751);
        assert!(!make("new").unwrap(), "it is there");
        // A session that was killed after its first step has left this.
        place.entry(OsStr::new("half")).create_directory(0).unwrap();
        assert!(make("half").unwrap() && mode("half") == 0o751);
        std::fs::create_dir(top.join("other")).unwrap();
        std::fs::set_permissions(top.join("other"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(!make("other").unwrap() && mode("other") == 0o700, "somebody uses it");
        std::os::unix::fs::symlink("other", top.join("link")).unwrap();
        assert!(make("link").is_err() && mode("other") == 0o700);
        std::fs::remove_dir_all(top).unwrap();
    }

    #[test]
    fn a_link_of_a_user_leads_nowhere() {
        // The temporary folder is not root's, so this link is like one of a user.
        let top = std::env::temp_dir().canonicalize().unwrap().join(format!("namespace-{}", std::process::id()));
        std::fs::create_dir_all(top.join("a/b")).unwrap();
        std::os::unix::fs::symlink("a", top.join("link")).unwrap();
        assert_eq!(Place::find(&top.join("a//./b/")).unwrap().path, top.join("a/b"));
        assert!(bu_sys::user_ids().1 == 0 || Place::find(&top.join("link/b")).is_err());
        assert_eq!(Place::find(&top.join("a/c")).err().unwrap().kind(), io::ErrorKind::NotFound);
        std::fs::remove_dir_all(top).unwrap();
    }
}
