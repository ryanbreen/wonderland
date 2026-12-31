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
/// Bytes in the letters of z-base-32 (RFC 6189, section 5.1.6).
pub fn spelled(raw: &[u8]) -> String {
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
                let name = spelled(&digest.unwrap_or_default()[..15]);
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
/// A program that listens at a socket for a home.
pub struct Server {
    pub name: &'static str,
    pub socket: &'static str,
    args: &'static [&'static str],
}
pub const GPG_AGENT: Server = Server {
    name: "gpg-agent",
    socket: AGENT,
    args: &["--use-standard-socket", "--daemon"],
};
/// Two of other packages, which gpg-connect-agent can talk to.
pub const DIRMNGR: Server = Server {
    name: "dirmngr",
    socket: "S.dirmngr",
    args: &["--daemon"],
};
pub const KEYBOXD: Server = Server {
    name: "keyboxd",
    socket: "S.keyboxd",
    args: &["--daemon"],
};
/// The agent of a home. `starts` is the program that becomes it where none runs, by its path, or
/// the usual one for None within.
pub fn agent(
    home: &Home,
    starts: Option<Option<&Path>>,
    tell: &dyn Fn(Step<'_>),
) -> Result<Client<UnixStream, UnixStream>> {
    let own = reach(home, &GPG_AGENT, starts, tell)?;
    let to = own.try_clone();
    let to = to.map_err(|e| Fault::system(fault::GNUPG, &e))?;
    Client::new(own, to)
}
/// The same for any of them, before a word was said.
pub fn reach(
    home: &Home,
    server: &Server,
    starts: Option<Option<&Path>>,
    tell: &dyn Fn(Step<'_>),
) -> Result<UnixStream> {
    let none = || Fault::new(fault::GNUPG, fault::NO_AGENT);
    let path = Sockets::of(home, true).path(server.socket);
    if let Ok(own) = connect(&path) {
        return Ok(own);
    }
    let starts = starts.ok_or_else(none)?;
    let named = starts.map(Path::to_owned);
    let own = named.or_else(|| program(server.name)).ok_or_else(none)?;
    tell(Step::Starts(&own));
    let command = || {
        let mut command = Command::new(&own);
        if !home.usual {
            command.args([OsString::from("--homedir"), home.path.clone().into()]);
        }
        command.stdin(Stdio::null()).stdout(Stdio::null());
        command
    };
    // It stays when we are gone, and whoever reads our messages must not wait for its end.
    let mut first = command();
    first.args(server.args).stderr(Stdio::null());
    // The first process of the agent ends when the socket is there, and also where another program
    // was faster.
    let mut child = first.spawn().map_err(|e| Fault::system(fault::GNUPG, &e))?;
    let start = Instant::now();
    let mut told = None;
    let mut ended = false;
    loop {
        if let Ok(own) = connect(&path) {
            let _ = child.try_wait();
            tell(Step::Connected);
            return Ok(own);
        }
        let left = PATIENCE.saturating_sub(start.elapsed().as_secs());
        if left == 0 || ended {
            // Its options are the usual reason, and here it can tell.
            let _ = command().arg("--gpgconf-test").status();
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
/// What the agent hears about the terminal and the language of the user, as words for OPTION.
/// `given` is what options say instead of the environment.
pub fn surroundings(given: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let var = |name: &str| env::var(name).ok().filter(|own| !own.is_empty());
    let mut all = vec!["allow-pinentry-notify".to_owned()];
    let mut add = |name: &str, usual: Option<String>| {
        all.extend(given(name).or(usual).map(|own| format!("{name}={own}")));
    };
    let terminal = (0..3).find_map(bu_sys::identity::session::terminal_name);
    let terminal = terminal.map(|own| Path::new("/dev").join(own).to_string_lossy().into_owned());
    add("ttyname", var("GPG_TTY").or(terminal));
    add("ttytype", var("TERM"));
    add("display", var("DISPLAY"));
    add("xauthority", var("XAUTHORITY"));
    let words = |name: &str| var("LC_ALL").or_else(|| var(name)).or_else(|| var("LANG"));
    add("lc-ctype", words("LC_CTYPE"));
    add("lc-messages", words("LC_MESSAGES"));
    for name in [
        "WAYLAND_DISPLAY",
        "XDG_SESSION_TYPE",
        "DBUS_SESSION_BUS_ADDRESS",
        "GTK_IM_MODULE",
        "QT_IM_MODULE",
        "XMODIFIERS",
        "PINENTRY_USER_DATA",
    ] {
        all.extend(var(name).map(|own| format!("putenv={name}={own}")));
    }
    all
}

/// The folders whose names gpgconf tells: its own is where the programs are.
pub fn folder(name: &str) -> Option<PathBuf> {
    let own = || Some(env::current_exe().ok()?.parent()?.to_owned());
    Some(match name {
        "sysconfdir" => "/etc/gnupg".into(),
        "bindir" => own().unwrap_or_else(|| "/usr/bin".into()),
        "libexecdir" | "libdir" => "/usr/lib/gnupg".into(),
        "datadir" => "/usr/share/gnupg".into(),
        _ => return None,
    })
}

/// Go on as another user, by name or number, with that user's own home and nothing of the caller's.
/// Only root can.
pub fn become_user(name: &OsStr) -> std::result::Result<(), String> {
    use bu_privilege::{Accounts, System};
    let shown = name.to_string_lossy();
    let user = System.user(name).or_else(|| {
        let id = bu_privilege::id(name).ok()?;
        System.user_by_id(id)
    });
    let user = user.ok_or_else(|| format!("unknown user '{shown}'"))?;
    if (user.uid, user.uid) == bu_sys::user_ids() {
        return Ok(());
    }
    let failed =
        |e: io::Error| format!("cannot become user '{shown}': {}", bu_diag::file_error(&e));
    let groups = System.groups(&user).map_err(failed)?;
    let (uid, gid) = (user.uid, user.gid);
    bu_sys::process::setresgid(gid, gid, gid).map_err(failed)?;
    bu_sys::process::take_account_groups(user.name.as_bytes(), gid, &groups).map_err(failed)?;
    bu_sys::process::setresuid(uid, uid, uid).map_err(failed)?;
    env::remove_var("GNUPGHOME");
    env::set_var("HOME", &user.home);
    env::set_var("PATH", "/usr/local/bin:/usr/bin:/bin");
    Ok(())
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
