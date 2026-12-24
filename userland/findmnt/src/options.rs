//! The options of an entry in fstab: whose each one is, and what is in effect without them.

/// The options that change with a mount, and the one that holds without each.
const PAIRS: [(&str, &str); 26] = [
    ("rw", "ro"),
    ("exec", "noexec"),
    ("suid", "nosuid"),
    ("dev", "nodev"),
    ("async", "sync"),
    ("", "dirsync"),
    ("", "remount"),
    ("", "bind"),
    ("", "rbind"),
    ("loud", "silent"),
    ("nomand", "mand"),
    ("atime", "noatime"),
    ("noiversion", "iversion"),
    ("diratime", "nodiratime"),
    ("norelatime", "relatime"),
    ("nostrictatime", "strictatime"),
    ("nolazytime", "lazytime"),
    ("", "unbindable"),
    ("", "runbindable"),
    ("", "private"),
    ("", "rprivate"),
    ("", "slave"),
    ("", "rslave"),
    ("", "shared"),
    ("", "rshared"),
    ("symfollow", "nosymfollow"),
];
/// The options that only mount(8) reads.
const USER: &str = "defaults auto noauto user nouser users nousers owner noowner group nogroup \
    _netdev nofail loop offset sizelimit comment uhelper helper encryption";

#[derive(PartialEq)]
enum Owner {
    Mount,
    FileSystem,
    User,
}

fn owner(option: &[u8]) -> Owner {
    let name = option.split(|&b| b == b'=').next().unwrap_or(option);
    let is = |text: &str| text.as_bytes() == name;
    if name == option && (is("move") || PAIRS.iter().any(|&(off, on)| is(off) || is(on))) {
        Owner::Mount
    } else if name.starts_with(b"x-") || name.starts_with(b"X-") || USER.split(' ').any(is) {
        Owner::User
    } else {
        Owner::FileSystem
    }
}

fn of(options: &[u8], whose: Owner) -> Vec<u8> {
    let list = options.split(|&b| b == b',');
    let list = list.filter(|option| !option.is_empty() && *option != b"defaults");
    let list = list.filter(|option| owner(option) == whose);
    list.collect::<Vec<_>>().join(&b',')
}

/// The options that belong to the mount.
pub fn vfs(options: &[u8]) -> Vec<u8> {
    of(options, Owner::Mount)
}
/// Those that its file system gets.
pub fn fs(options: &[u8]) -> Vec<u8> {
    of(options, Owner::FileSystem)
}
/// Those that mount(8) and other programs read.
pub fn user(options: &[u8]) -> Vec<u8> {
    of(options, Owner::User)
}

/// What holds for each option of a mount, named or not.
pub fn every(options: &[u8]) -> Vec<u8> {
    let mut set = [false; PAIRS.len()];
    let mut moved = false;
    for option in options.split(|&b| b == b',') {
        // An option for users closes what could give them a privilege.
        let closed: &[&str] = match option.split(|&b| b == b'=').next().unwrap_or(option) {
            b"user" | b"users" => &["noexec", "nosuid", "nodev"],
            b"owner" | b"group" => &["nosuid", "nodev"],
            _ => &[],
        };
        for (at, (off, on)) in PAIRS.iter().enumerate() {
            if option == on.as_bytes() || closed.contains(on) {
                set[at] = true;
            } else if option == off.as_bytes() {
                set[at] = false;
            }
        }
        moved |= option == b"move";
    }
    let names = PAIRS.iter().zip(set);
    let names = names.map(|((off, on), set)| if set { *on } else { *off });
    let names = names.chain(moved.then_some("move"));
    let names: Vec<_> = names.filter(|name| !name.is_empty()).collect();
    names.join(",").into()
}
