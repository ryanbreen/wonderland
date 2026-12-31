//! Buses that this program cannot reach at an address of its own: in a container that systemd-machined knows, of another
//! user, and of a capsule. org.freedesktop.machine1(5) names the first process of a container, and proc(5) has the root
//! that it sees.
use crate::{trusted, Bus, Object, Result, Value};
use bu_sys::{namespace, passing, process, shell};
use std::{
    ffi::CStr,
    fs::{self, File},
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::AsFd,
        unix::{fs::MetadataExt, net::UnixStream},
    },
};

/// The system, or the part of one, that a command talks with.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Place {
    /// The system that this runs in.
    #[default]
    Here,
    /// Another one, over ssh: [USER@]HOST[:PORT][/CONTAINER].
    Host(String),
    /// A container here: [USER@]NAME, where .host is this system.
    Machine(String),
    /// A capsule, which is a service manager of its own for a user that lives only as long: capsule@.service(5).
    Capsule(String),
}

const MACHINES: Object = Object {
    at: "org.freedesktop.machine1",
    path: "/org/freedesktop/machine1",
    interface: "org.freedesktop.machine1.Manager",
};
const MACHINE: &str = "org.freedesktop.machine1.Machine";
/// EHOSTDOWN, by which systemd's programs say that no such container runs.
const DOWN: i32 = 112;

/// The user and the container of --machine. No user stands for root, and no container for this system.
pub fn machine(text: &str) -> Option<(Option<String>, Option<&str>)> {
    let (user, name) = match text.split_once('@') {
        Some(("", "")) => return None,
        Some((user, name)) => (Some(user), name),
        None if text.is_empty() => return None,
        None => (None, text),
    };
    let user = match user {
        Some("") => {
            let own = bu_sys::accounts::user_by_id(bu_sys::user_ids().1)?;
            Some(String::from_utf8_lossy(&own.name).into_owned())
        }
        user => user.map(str::to_owned),
    };
    let name = Some(name).filter(|name| !["", ".host"].contains(name));
    name.is_none_or(valid).then_some((user, name))
}

/// Whether it can name a container or a capsule: a part of a path that is no way out of a folder.
pub fn valid(name: &str) -> bool {
    let good = |b: u8| b.is_ascii_alphanumeric() || b"-_.".contains(&b);
    (1..=64).contains(&name.len()) && !name.starts_with(['.', '-']) && name.bytes().all(good)
}

/// The containers that run here, by name.
pub fn machines(bus: &mut Bus) -> Result<Vec<String>> {
    let found = bus.call(MACHINES, "ListMachines", vec![])?;
    let rows = found.first().map(Value::items).unwrap_or_default();
    // Each is a name, a class, a service, and a path. A virtual machine has no processes here.
    let word =
        |row: &Value, at: usize| row.items().get(at).and_then(Value::text).map(str::to_owned);
    let containers = rows
        .iter()
        .filter(|row| word(row, 1).as_deref() == Some("container"));
    let mut names: Vec<_> = containers.filter_map(|row| word(row, 0)).collect();
    names.retain(|name| valid(name));
    names.sort();
    Ok(names)
}

/// The first process of a container.
pub fn leader(name: &str) -> Result<u32> {
    let down = || io::Error::from_raw_os_error(DOWN);
    let mut bus = Bus::system()?;
    let found = bus.call(MACHINES, "GetMachine", vec![name.into()]);
    let found = found.map_err(|e| match e.name() {
        "AccessDenied" => e,
        _ => down().into(),
    })?;
    let path = found
        .first()
        .and_then(Value::text)
        .unwrap_or_default()
        .to_owned();
    let of = Object {
        path: &path,
        interface: MACHINE,
        ..MACHINES
    };
    if bus.get(of, "Class")?.text() != Some("container") {
        return Err(io::Error::from(ErrorKind::Unsupported).into());
    }
    let leader = bus.get(of, "Leader")?.number();
    let leader = leader.and_then(|pid| u32::try_from(pid).ok());
    Ok(leader.filter(|&pid| pid > 1).ok_or_else(down)?)
}

/// What a process sees as the root, and its namespace of users if that is not the one of this process.
struct Room {
    root: File,
    users: Option<File>,
}

impl Room {
    fn of(pid: u32) -> io::Result<Self> {
        let folder = format!("/proc/{pid}");
        let root = File::open(format!("{folder}/root"))?;
        let users = File::open(format!("{folder}/ns/user"))?;
        let own = fs::metadata("/proc/self/ns/user")?;
        let theirs = users.metadata()?;
        let same = (own.dev(), own.ino()) == (theirs.dev(), theirs.ino());
        Ok(Self {
            root,
            users: (!same).then_some(users),
        })
    }

    /// Go there for good.
    fn enter(&self) -> io::Result<()> {
        bu_sys::change_directory(self.root.as_fd())?;
        process::chroot(c".")?;
        match &self.users {
            Some(users) => namespace::setns(users.as_fd(), namespace::NEWUSER),
            None => Ok(()),
        }
    }
}

/// Connect to the bus of a system, or with `own` to the one of a user there, as that user. The result has the number of
/// the user, by which the bus knows who asks.
fn connect(room: Option<Room>, user: Option<&str>, own: bool) -> io::Result<(UnixStream, u32)> {
    if let Some(room) = &room {
        room.enter()?;
    }
    let (uid, gid) = match user {
        Some(user) => {
            let found = bu_sys::accounts::find_user(user.as_bytes())?;
            let found = found.ok_or_else(|| io::Error::from(ErrorKind::NotFound))?;
            (found.uid, found.gid)
        }
        None => (0, 0),
    };
    if bu_sys::user_ids().1 != uid || room.is_some() {
        process::setgroups(&[])?;
        process::setgid(gid)?;
        process::setuid(uid)?;
    }
    let path = match own {
        true => format!("/run/user/{uid}/bus"),
        false => "/run/dbus/system_bus_socket".into(),
    };
    Ok((UnixStream::connect(path)?, uid))
}

/// The same in a process of its own, for there is no way back from another root and another user.
fn from_there(room: Option<Room>, user: Option<&str>, own: bool) -> io::Result<(UnixStream, u32)> {
    let (mut near, mut far) = UnixStream::pair()?;
    let child = match shell::fork()? {
        shell::Fork::Child => {
            drop(near);
            let told = connect(room, user, own).and_then(|(stream, uid)| {
                passing::send_file(&far, 1, stream.as_fd())?;
                far.write_all(&uid.to_ne_bytes())
            });
            if let Err(e) = &told {
                let code = e.raw_os_error().unwrap_or(match e.kind() {
                    ErrorKind::NotFound => 2,
                    _ => 5,
                });
                let _ = far.write_all(&[&[0][..], &code.to_ne_bytes()].concat());
            }
            std::process::exit(0)
        }
        shell::Fork::Parent(child) => child,
    };
    drop(far);
    let mut first = [0];
    let mut word = [0; 4];
    let answer = passing::receive_file(&near, &mut first).and_then(|(count, file)| {
        near.read_exact(&mut word)?;
        Ok((count, file))
    });
    let _ = shell::wait(child, true, false);
    match answer? {
        (1, Some(file)) if first == [1] => {
            let stream = UnixStream::from(std::os::fd::OwnedFd::from(file));
            Ok((stream, u32::from_ne_bytes(word)))
        }
        (1, None) if first == [0] => Err(io::Error::from_raw_os_error(i32::from_ne_bytes(word))),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

/// The root of a container. Its files are its own and can lead anywhere, so whoever reads there says which folders may not
/// be links.
pub fn root(name: &str) -> Result<File> {
    Ok(room(name)?.root)
}

fn room(name: &str) -> Result<Room> {
    let pid = leader(name)?;
    let room = Room::of(pid)?;
    // The number can be another process by now, and only the leader has the container's root.
    if leader(name)? != pid {
        return Err(io::Error::from_raw_os_error(DOWN).into());
    }
    Ok(room)
}

/// The bus of the system in a container or here, or with `own` the one of a user there.
pub fn inside(text: &str, own: bool) -> Result<Bus> {
    let (user, name) = machine(text).ok_or_else(|| io::Error::from_raw_os_error(22))?;
    let room = match name {
        Some(name) => Some(room(name)?),
        None if user.is_none() => return if own { Bus::session() } else { Bus::system() },
        None => None,
    };
    let (stream, uid) = from_there(room, user.as_deref(), own)?;
    Bus::over_as(stream, uid)
}

/// The manager of a capsule, without a bus between.
pub fn capsule(name: &str) -> Result<Bus> {
    let folder = format!("/run/capsules/{name}");
    // The folder is systemd's gift to the user of the capsule, and nobody else can make one there.
    let owner = fs::symlink_metadata(&folder)?.uid();
    let stream = UnixStream::connect(format!("{folder}/systemd/private"))?;
    trusted(&stream, |uid| uid == owner)?;
    Bus::open(stream)
}

#[test]
fn a_machine_has_a_user_or_a_name() {
    let of = |text| machine(text).map(|(user, name)| (user, name.map(str::to_owned)));
    let pair = |user: Option<&str>, name: Option<&str>| {
        Some((user.map(str::to_owned), name.map(str::to_owned)))
    };
    assert_eq!(of("box"), pair(None, Some("box")));
    assert_eq!(of("me@box"), pair(Some("me"), Some("box")));
    assert_eq!(of(".host"), pair(None, None));
    assert_eq!(of("me@"), pair(Some("me"), None));
    assert_eq!(of("me@.host"), pair(Some("me"), None));
    assert!(of("@box").is_some_and(|(user, _)| user.is_some()));
    for bad in [
        "",
        "@",
        "a b",
        "../x",
        "me@..",
        "me@a/b",
        "-x",
        &"a".repeat(65),
    ] {
        assert_eq!(of(bad), None, "{bad}");
    }
}
