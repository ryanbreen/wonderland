//! Where the agent of a home folder is found, and how it is started where nobody did that yet.
use crate::{
    client::Client,
    fault::{self, Fault, Result},
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder},
    io,
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt},
            net::UnixStream,
        },
    },
    path::{absolute, Path, PathBuf},
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

/// The names of the sockets in their folder.
pub const AGENT: &str = "S.gpg-agent";
pub const EXTRA: &str = "S.gpg-agent.extra";
pub const BROWSER: &str = "S.gpg-agent.browser";
pub const SSH: &str = "S.gpg-agent.ssh";

/// The folder with the keys, and whether it is the usual one.
#[derive(Clone, Debug, PartialEq)]
pub struct Home {
    pub path: PathBuf,
    pub usual: bool,
}
impl Home {
    /// The one that was named, or that of the environment, or else the usual one.
    pub fn find(named: Option<&OsStr>) -> Self {
        let set = |name: &str| env::var_os(name).filter(|own| !own.is_empty());
        let usual = PathBuf::from(set("HOME").unwrap_or_default());
        let usual = Path::new("/").join(usual).join(".gnupg");
        let named = named.map(OsStr::to_owned).or_else(|| set("GNUPGHOME"));
        let path = named.map_or_else(|| usual.clone(), |own| whole(&own));
        Self {
            usual: path == usual,
            path,
        }
    }
}
/// A folder from the root on, with the ~ of a shell for the user's own, and no / at its end.
fn whole(name: &OsStr) -> PathBuf {
    let raw = name.as_bytes();
    let path = match raw.strip_prefix(b"~") {
        Some(rest) if rest.is_empty() || rest[0] == b'/' => {
            let mut own = env::var_os("HOME").unwrap_or_default();
            own.push(OsStr::from_bytes(rest));
            PathBuf::from(own)
        }
        _ => PathBuf::from(name),
    };
    let path = if path.is_absolute() {
        path
    } else {
        absolute(&path).unwrap_or(path)
    };
    let raw = path.as_os_str().as_bytes();
    let end = raw.iter().rposition(|b| *b != b'/').map_or(1, |at| at + 1);
    OsStr::from_bytes(&raw[..end.min(raw.len())]).into()
}

/// What stands in the way of a folder that is not the home itself.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Flaws {
    /// There is no folder for the files of a user while the system runs.
    pub no_base: bool,
    /// It is somebody else's, or open to others, or no folder.
    pub rights: bool,
    pub other: bool,
}
/// Where the sockets of a home are, or would be if nothing stood in the way.
#[derive(Debug)]
pub struct Sockets {
    pub folder: PathBuf,
    pub flaws: Flaws,
    /// The one beside the home, which may be of no use.
    pub wanted: PathBuf,
}
/// The letters of z-base-32, which a name for people is made of.
fn letters(raw: &[u8]) -> String {
    const ALL: &[u8; 32] = b"ybndrfg8ejkmcpqxot1uwisza345h769";
    let (mut out, mut left, mut count) = (String::new(), 0u32, 0);
    for b in raw {
        left = left << 8 | u32::from(*b);
        count += 8;
        while count >= 5 {
            count -= 5;
            out.push(char::from(ALL[(left >> count & 31) as usize]));
        }
    }
    out
}
/// Whether a folder is the user's alone. An error is that there is none.
fn is_private(path: &Path, strict: bool) -> io::Result<bool> {
    let own = path.symlink_metadata()?;
    let mask = if strict { 0o77 } else { 0 };
    Ok(own.is_dir() && own.uid() == bu_sys::user_ids().1 && own.mode() & mask == 0)
}
impl Sockets {
    /// The folder for a home, which is made where it is missing and may be.
    pub fn of(home: &Home, makes: bool) -> Self {
        let user = bu_sys::user_ids().1;
        let bases = ["/run", "/var/run"].map(|own| Path::new(own).join(format!("user/{user}")));
        let base = bases.into_iter().find(|own| own.is_dir());
        Self::below(home, base, makes)
    }
    fn below(home: &Home, base: Option<PathBuf>, makes: bool) -> Self {
        let mut own = Self {
            folder: home.path.clone(),
            flaws: Flaws::default(),
            wanted: home.path.clone(),
        };
        let Some(base) = base else {
            own.flaws.no_base = true;
            return own;
        };
        let first = base.join("gnupg");
        let mut all = vec![first.clone()];
        own.wanted = match home.usual {
            true => first,
            false => {
                own.flaws.other = true;
                let name = home.path.as_os_str().as_bytes();
                let digest = bu_hash::new("sha1", None).map(|mut own| {
                    own.update(name);
                    own.finish()
                });
                let name = letters(&digest.unwrap_or_default()[..15]);
                first.join(format!("d.{name}"))
            }
        };
        if !home.usual {
            all.push(own.wanted.clone());
        }
        let mut good = is_private(&base, false).unwrap_or(false);
        for path in all {
            if !good {
                break;
            }
            if makes && !path.exists() {
                let _ = DirBuilder::new().mode(0o700).create(&path);
            }
            good = is_private(&path, true).unwrap_or(!makes);
        }
        own.flaws.rights = !good;
        if good {
            own.folder.clone_from(&own.wanted);
        }
        own
    }
    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.join(name)
    }
}

/// Whether the user, or root, is at the other end.
fn is_own(socket: &UnixStream) -> bool {
    let user = bu_sys::socket::peer_user(socket.as_fd());
    user.is_ok_and(|user| [0, bu_sys::user_ids().1].contains(&user))
}
/// Someone who listens at this path and belongs to the user.
pub fn connect(path: &Path) -> io::Result<UnixStream> {
    let own = UnixStream::connect(path)?;
    match is_own(&own) {
        true => Ok(own),
        false => Err(io::ErrorKind::PermissionDenied.into()),
    }
}
/// What a program can tell while it looks for the agent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step<'a> {
    Starts(&'a Path),
    Waits(u64),
    Connected,
}
/// How long the agent has for its start, in seconds.
const PATIENCE: u64 = 8;

/// The program with this name: beside the one that runs, or where a shell would find it.
pub fn program(name: &str) -> Option<PathBuf> {
    let beside = env::current_exe().ok();
    let beside = beside.as_deref().and_then(Path::parent).map(Path::to_owned);
    let path = env::var_os("PATH").unwrap_or_default();
    let mut all: Vec<PathBuf> = beside.into_iter().collect();
    // What a folder in this place alone would have is no program of the system.
    all.extend(env::split_paths(&path).filter(|own| own.is_absolute()));
    all.into_iter().map(|own| own.join(name)).find(|own| {
        let is_it = fs::metadata(own).ok();
        is_it.is_some_and(|own| own.is_file() && own.mode() & 0o111 != 0)
    })
}
/// The agent of a home. `starts` is the program that becomes it where none runs, by its path, or
/// the usual one for None within.
pub fn agent(
    home: &Home,
    starts: Option<Option<&Path>>,
    tell: &dyn Fn(Step<'_>),
) -> Result<Client<UnixStream, UnixStream>> {
    let none = || Fault::new(fault::GNUPG, fault::NO_AGENT);
    let path = Sockets::of(home, true).path(AGENT);
    if let Ok(own) = connect(&path) {
        return talks(own);
    }
    let starts = starts.ok_or_else(none)?;
    let named = starts.map(Path::to_owned);
    let own = named.or_else(|| program("gpg-agent")).ok_or_else(none)?;
    tell(Step::Starts(&own));
    let mut command = Command::new(&own);
    if !home.usual {
        command.args([OsString::from("--homedir"), home.path.clone().into()]);
    }
    command.args(["--use-standard-socket", "--daemon"]);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    // The first process of the agent ends when the socket is there, and also where another program
    // was faster.
    let mut child = command
        .spawn()
        .map_err(|e| Fault::system(fault::GNUPG, &e))?;
    let start = Instant::now();
    let mut told = None;
    let mut ended = false;
    loop {
        if let Ok(own) = connect(&path) {
            let _ = child.try_wait();
            tell(Step::Connected);
            return talks(own);
        }
        let left = PATIENCE.saturating_sub(start.elapsed().as_secs());
        if left == 0 || ended {
            return Err(none());
        }
        // Without a child left to wait for, one more look tells.
        ended = child.try_wait().is_ok_and(|own| own.is_some());
        if start.elapsed() > Duration::from_millis(500) && told != Some(left) {
            tell(Step::Waits(left));
            told = Some(left);
        }
        sleep(Duration::from_millis(if ended { 200 } else { 10 }));
    }
}
fn talks(own: UnixStream) -> Result<Client<UnixStream, UnixStream>> {
    let to = own.try_clone();
    let to = to.map_err(|e| Fault::system(fault::GNUPG, &e))?;
    Client::new(own, to)
}

#[test]
fn a_home_has_its_own_sockets() {
    use std::os::unix::fs::PermissionsExt;
    let base = env::temp_dir().join(format!("bu-assuan-{}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&base).unwrap();
    let home = |path: &str, usual| Home {
        path: path.into(),
        usual,
    };
    let other = home("/work/x4", false);
    let find = |own: &Home, makes| Sockets::below(own, Some(base.clone()), makes);
    let first = base.join("gnupg");
    let second = first.join("d.iknoe1p4rfib8bp3wh3timco");
    assert_eq!(find(&other, false).folder, second);
    assert!(!first.exists());
    assert_eq!(find(&other, true).folder, second);
    assert!(second.is_dir());
    assert_eq!(find(&home("/x", true), true).folder, first);
    fs::set_permissions(&first, fs::Permissions::from_mode(0o755)).unwrap();
    let own = find(&other, true);
    assert!(own.folder == other.path && own.flaws.rights && own.wanted == second);
    assert_eq!(Sockets::below(&other, None, true).folder, other.path);
    fs::remove_dir_all(&base).unwrap();
    assert_eq!(whole(OsStr::new("/a//b//")), Path::new("/a//b"));
    assert_eq!(whole(OsStr::new("//")).as_os_str(), "/");
}
