//! Who may log in: the accounts that sshd_config(5) allows and denies, and
//! the public keys that it finds for one.
use crate::{
    config::shown,
    file::{Config, Connection},
    grant::{self, Grant},
    keys::rsa_bits,
    patterns,
};
use bu_ssh::{key, wire::Fields};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::Read,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf},
};

/// The largest file of keys that is read.
const MAX_KEYS: u64 = 64 * 1024;

/// Why the lists of users and groups keep a user out, as the log says it.
pub fn refusal(config: &Config, to: &Connection) -> Option<String> {
    let user = to.user.as_deref().unwrap_or_default();
    let listed = |name| {
        let entries: Vec<_> = config.every(name, Some(to)).into_iter().flatten().collect();
        let fits = |entry: &&Vec<u8>| {
            let (name, host) = patterns::split(entry);
            let client = |list| to.address.is_some_and(|a| patterns::address(list, a));
            patterns::list(name, user) && host.is_none_or(client)
        };
        (!entries.is_empty()).then(|| entries.iter().any(fits))
    };
    let member = |name| {
        let entries: Vec<_> = config.every(name, Some(to)).into_iter().flatten().collect();
        let fits = |entry: &&Vec<u8>| patterns::any(entry, &to.groups);
        (!entries.is_empty()).then(|| entries.iter().any(fits))
    };
    let why = if listed("denyusers") == Some(true) {
        "listed in DenyUsers"
    } else if listed("allowusers") == Some(false) {
        "not listed in AllowUsers"
    } else if member("denygroups") == Some(true) {
        "a group is listed in DenyGroups"
    } else if member("allowgroups") == Some(false) {
        "none of user's groups are listed in AllowGroups"
    } else {
        return None;
    };
    let from = to.address.map(|a| a.to_string()).unwrap_or_default();
    let user = shown(user);
    Some(format!("User {user} from {from} not allowed because {why}"))
}

/// The account that a file belongs to.
pub struct Owner<'a> {
    pub name: &'a str,
    pub uid: u32,
    pub home: &'a str,
}
impl Owner<'_> {
    /// A path with the tokens %%, %h, %U, and %u. Another one has no meaning,
    /// so that the path has none.
    pub fn path(&self, text: &[u8]) -> Result<PathBuf, String> {
        let mut out = Vec::new();
        let mut bytes = text.iter();
        while let Some(byte) = bytes.next() {
            if *byte != b'%' {
                out.push(*byte);
                continue;
            }
            match bytes.next() {
                Some(b'%') => out.push(b'%'),
                Some(b'h') => out.extend_from_slice(self.home.as_bytes()),
                Some(b'U') => out.extend_from_slice(self.uid.to_string().as_bytes()),
                Some(b'u') => out.extend_from_slice(self.name.as_bytes()),
                _ => return Err(format!("{}: unknown token", shown(text))),
            }
        }
        Ok(PathBuf::from(OsString::from_vec(out)))
    }
}

/// Refuse a path that someone other than the owners could change: each part
/// of it, from the root down, must be theirs, writable by no one else, and no
/// symbolic link.
pub fn check_path(path: &Path, owners: [u32; 2], directory: bool) -> Result<(), String> {
    let mut full = PathBuf::new();
    let mut parts = path.components().peekable();
    if parts.peek() != Some(&Component::RootDir) {
        return Err(format!("{} is not an absolute path", path.display()));
    }
    while let Some(part) = parts.next() {
        if !matches!(part, Component::RootDir | Component::Normal(_)) {
            return Err(format!("{} is not a plain path", path.display()));
        }
        full.push(part);
        let name = full.display();
        let found = fs::symlink_metadata(&full);
        let meta = found.map_err(|e| format!("{name}: {}", bu_diag::file_error(&e)))?;
        let last = parts.peek().is_none();
        let kind = if directory || !last {
            meta.is_dir()
        } else {
            meta.is_file()
        };
        if !kind {
            return Err(format!("{name} is not the right kind of file"));
        }
        if !owners.contains(&meta.uid()) || meta.mode() & 0o022 != 0 {
            return Err(format!("bad ownership or modes for {name}"));
        }
    }
    Ok(())
}

/// The lines of a file of keys, without the empty ones and the comments.
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let lines = text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    lines.filter(|line| !line.is_empty() && !line.starts_with(b"#"))
}
/// The key of a line, and what it is good for. None when the line has no key, or an option
/// that this server does not know.
fn granted(line: &[u8]) -> Option<(Vec<u8>, Grant)> {
    if let Some(key) = key::line(line) {
        return Some((key, Grant::default()));
    }
    let (options, rest) = grant::split(line);
    Some((key::line(rest)?, Grant::read(options)?))
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    let name = path.display();
    let reason = |e: std::io::Error| format!("{name}: {}", bu_diag::file_error(&e));
    // The path was checked: nothing may take its place, or keep the server
    // waiting.
    let flags = bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags as i32)
        .open(path)
        .map_err(reason)?;
    if !file.metadata().map_err(reason)?.is_file() {
        return Err(format!("{name} is not a regular file"));
    }
    let mut text = Vec::new();
    file.take(MAX_KEYS + 1)
        .read_to_end(&mut text)
        .map_err(reason)?;
    if text.len() as u64 > MAX_KEYS {
        return Err(format!("{name} is larger than {MAX_KEYS} bytes"));
    }
    Ok(text)
}

/// The time as 14 digits, in UTC or in the zone of the system.
fn now(utc: bool) -> String {
    let zone = match utc {
        true => bu_time::Zone::utc(),
        false => bu_utmp::zone(),
    };
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let seconds = since.map_or(0, |since| since.as_secs() as i64);
    bu_utmp::date(&zone, seconds, "%Y%m%d%H%M%S")
}

/// What the key is good for, if the files of AuthorizedKeysFile hold it. The faults of those
/// that cannot be used are for the log.
pub fn authorizes(
    config: &Config,
    to: &Connection,
    owner: &Owner,
    key: &[u8],
    log: &mut Vec<String>,
) -> Option<Grant> {
    let usual = [
        b".ssh/authorized_keys".to_vec(),
        b".ssh/authorized_keys2".to_vec(),
    ];
    let named = config.values("authorizedkeysfile", Some(to));
    for file in named.map_or(&usual[..], Vec::as_slice) {
        if file.eq_ignore_ascii_case(b"none") {
            continue;
        }
        let pattern = match owner.path(file) {
            Ok(path) => Path::new(owner.home).join(path),
            Err(why) => {
                log.push(why);
                continue;
            }
        };
        for path in patterns::files(&pattern) {
            let text = check_path(&path, [0, owner.uid], false).and_then(|()| read(&path));
            let text = match text {
                Ok(text) => text,
                Err(why) => {
                    log.push(why);
                    continue;
                }
            };
            let known = lines(&text).filter_map(granted);
            for (_, grant) in known.filter(|(known, grant)| known == key && !grant.authority) {
                match grant.refusal(to.address, now) {
                    None => return Some(grant),
                    Some(why) => log.push(format!("{}: {why}", path.display())),
                }
            }
        }
    }
    None
}

/// Why no login may use the key with this algorithm for its signature, of all those that a file
/// could name.
pub fn unwanted(
    config: &Config,
    to: &Connection,
    algorithm: &[u8],
    offered: &[u8],
) -> Option<String> {
    let to = Some(to);
    if Fields(offered).string().is_err() {
        return Some("malformed key".into());
    }
    if !config.says_yes("pubkeyauthentication", to) {
        return Some("PubkeyAuthentication is no".into());
    }
    if !patterns::list(config.word("pubkeyacceptedalgorithms", to), algorithm) {
        return Some(format!(
            "key type {} is not in PubkeyAcceptedAlgorithms",
            shown(algorithm)
        ));
    }
    let least = config.number("requiredrsasize", to) as usize;
    if let Some(bits) = rsa_bits(offered).filter(|bits| *bits < least) {
        return Some(format!("RSA key of {bits} bits is under RequiredRSASize"));
    }
    let file = config.given("revokedkeys", to)?;
    let path = Path::new(OsStr::from_bytes(file));
    let revoked = match read(path) {
        Ok(text) => text,
        // Without the list any key could be one of it.
        Err(why) => return Some(format!("cannot read the revoked keys: {why}")),
    };
    for line in lines(&revoked) {
        match key::line(line) {
            Some(known) if known == offered => return Some("key is revoked".into()),
            Some(_) => {}
            None => return Some(format!("{}: a line is not a key", path.display())),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn config(text: &str) -> Config {
        let mut config = Config::default();
        config.file(b"c", text.as_bytes()).unwrap();
        config
    }
    fn bob() -> Connection {
        Connection {
            user: Some(b"bob".to_vec()),
            groups: vec![b"staff".to_vec(), b"dev".to_vec()],
            address: Some("10.1.1.1".parse().unwrap()),
            ..Connection::default()
        }
    }

    // Each answer is that of the original to a login of bob, who is in staff
    // and dev.
    #[test]
    fn users_and_groups_are_let_in_or_kept_out() {
        for (text, why) in [
            ("", None),
            ("AllowUsers al bob", None),
            ("AllowUsers al,b*", None),
            ("AllowUsers bob@10.0.0.0/8", None),
            (
                "AllowUsers bob@192.168.0.0/16",
                Some("not listed in AllowUsers"),
            ),
            ("AllowUsers al\nAllowUsers bob", None),
            ("AllowUsers *,!bob", Some("not listed in AllowUsers")),
            ("AllowUsers bob\nDenyUsers b?b", Some("listed in DenyUsers")),
            ("DenyUsers bob@10.1.1.1", Some("listed in DenyUsers")),
            ("DenyUsers bob@10.1.1.2", None),
            ("AllowGroups wheel dev", None),
            (
                "AllowGroups wheel",
                Some("none of user's groups are listed in AllowGroups"),
            ),
            ("DenyGroups st*", Some("a group is listed in DenyGroups")),
            ("AllowUsers al\nMatch Address 10.*\nAllowUsers bob", None),
            (
                "Match Group dev\nDenyUsers bob",
                Some("listed in DenyUsers"),
            ),
        ] {
            let why = why.map(|w| format!("User bob from 10.1.1.1 not allowed because {w}"));
            assert_eq!(refusal(&config(text), &bob()), why, "{text}");
        }
    }

    fn put(out: &mut Vec<u8>, field: &[u8]) {
        out.extend_from_slice(&(field.len() as u32).to_be_bytes());
        out.extend_from_slice(field);
    }
    fn blob(parts: &[&[u8]]) -> Vec<u8> {
        let mut out = Vec::new();
        for part in parts {
            put(&mut out, part);
        }
        out
    }
    fn line(key: &[u8]) -> String {
        let kind = String::from_utf8_lossy(Fields(key).string().unwrap()).into_owned();
        let text = String::from_utf8(crate::keys::tests::encode(key)).unwrap();
        format!("{kind} {text} me@here\n")
    }

    #[test]
    fn keys_come_from_files_that_only_the_owner_can_change() {
        // The temporary folder has a link and shared folders above it, so the
        // files are below the working folder.
        let dir = std::env::current_dir()
            .unwrap()
            .join(format!("../target/sshd-access-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let uid = fs::metadata(&dir).unwrap().uid();
        let mode = |name: &str, mode| {
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        let key = blob(&[b"ssh-ed25519", &[7; 32]]);
        let other = blob(&[b"ssh-ed25519", &[8; 32]]);
        fs::create_dir_all(dir.join(".ssh")).unwrap();
        fs::write(dir.join(".ssh/authorized_keys2"), line(&key)).unwrap();
        fs::write(dir.join("bob.keys"), format!("# x\n\n{}", line(&other))).unwrap();
        symlink("bob.keys", dir.join("link")).unwrap();
        for name in ["", ".ssh"] {
            mode(name, 0o755);
        }
        mode("bob.keys", 0o644);
        mode(".ssh/authorized_keys2", 0o600);
        let owner = Owner {
            name: "bob",
            uid,
            home: dir.to_str().unwrap(),
        };
        let finds = |text: &str, key: &[u8]| {
            let mut log = Vec::new();
            let found = authorizes(&config(text), &bob(), &owner, key, &mut log);
            (found.is_some(), log.len())
        };
        assert_eq!(finds("", &key), (true, 0));
        assert_eq!(finds("", &other), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile none", &key), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile %u.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %h/*.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %x", &other), (false, 1));
        assert_eq!(finds("AuthorizedKeysFile link", &other), (false, 1));
        // The first line that is good for the client counts. One with an unknown option is not.
        let limited = ["no-such ", "from=\"192.0.2.1\" ", "command=\"x y\" ", ""];
        let limited: String = limited
            .map(|options| format!("{options}{}", line(&key)))
            .concat();
        fs::write(dir.join("limited"), limited).unwrap();
        mode("limited", 0o644);
        let config = config("AuthorizedKeysFile limited");
        let mut log = Vec::new();
        let grant = authorizes(&config, &bob(), &owner, &key, &mut log).unwrap();
        assert_eq!((grant.command, log.len()), (Some(b"x y".to_vec()), 1));
        mode("bob.keys", 0o664);
        assert_eq!(finds("AuthorizedKeysFile bob.keys", &other), (false, 1));
        mode(".ssh", 0o777);
        assert_eq!(finds("", &key), (false, 1));

        let refused = |text: &str, key: &[u8]| {
            unwanted(&self::config(text), &bob(), b"ssh-ed25519", key).is_some()
        };
        mode("bob.keys", 0o644);
        let list = dir.join("bob.keys");
        let list = format!("RevokedKeys {}", list.display());
        assert!(refused(&list, &other) && !refused(&list, &key));
        assert!(refused("RevokedKeys /none/such", &key));
        fs::write(dir.join("bob.keys"), "not a key\n").unwrap();
        assert!(refused(&list, &key));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_kind_and_size_of_a_key_can_keep_it_out() {
        let small = blob(&[
            b"ssh-rsa",
            &[1, 0, 1],
            &[&[0, 0x80][..], &[0; 255]].concat(),
        ]);
        let ed = blob(&[b"ssh-ed25519", &[7; 32]]);
        let refused = |text: &str, key: &[u8]| {
            let algorithm = match key == small {
                true => &b"rsa-sha2-256"[..],
                false => b"ssh-ed25519",
            };
            unwanted(&config(text), &bob(), algorithm, key).is_some()
        };
        assert!(!refused("", &small) && !refused("", &ed));
        assert!(!refused("RequiredRSASize 2048", &small));
        assert!(refused("RequiredRSASize 2049", &small));
        assert!(!refused("RequiredRSASize 2049", &ed));
        assert!(refused("PubkeyAuthentication no", &ed));
        assert!(refused(
            "PubkeyAcceptedAlgorithms ssh-ed25519,rsa-sha2-512",
            &small
        ));
        assert!(refused("PubkeyAcceptedAlgorithms rsa-sha2-*", &ed));
        assert!(refused("Match User bob\nPubkeyAuthentication no", &ed));
        assert!(!refused("Match User al\nPubkeyAuthentication no", &ed));
        assert!(refused("", b"\0\0"));
    }
}
