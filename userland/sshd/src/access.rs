//! Who may log in: the accounts that sshd_config(5) allows and denies, and
//! the public keys that it finds for one.
use crate::{
    config::shown,
    file::{Config, Connection},
    patterns,
};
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

/// The keys in a file, each as the bytes that a client sends. None when a line
/// is not `TYPE KEY [COMMENT]`, for the caller to leave out or to act on.
fn keys(text: &[u8]) -> impl Iterator<Item = Option<Vec<u8>>> + '_ {
    let lines = text.split(|b| *b == b'\n').map(<[u8]>::trim_ascii);
    let used = lines.filter(|line| !line.is_empty() && !line.starts_with(b"#"));
    used.map(|line| {
        let mut words = line
            .split(u8::is_ascii_whitespace)
            .filter(|w| !w.is_empty());
        let kind = words.next()?;
        let key = crate::keys::base64(words.next()?)?;
        (field(&key)?.0 == kind).then_some(key)
    })
}
/// The first of the strings that make up a key, and the rest.
fn field(key: &[u8]) -> Option<(&[u8], &[u8])> {
    let (length, rest) = key.split_first_chunk()?;
    rest.split_at_checked(u32::from_be_bytes(*length) as usize)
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

/// Whether the files of AuthorizedKeysFile hold the key. The faults of those
/// that cannot be used are for the log.
pub fn authorizes(
    config: &Config,
    to: &Connection,
    owner: &Owner,
    key: &[u8],
    log: &mut Vec<String>,
) -> bool {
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
            match text {
                Ok(text) if keys(&text).flatten().any(|known| known == key) => return true,
                Ok(_) => {}
                Err(why) => log.push(why),
            }
        }
    }
    false
}

/// Why no login may use the key, of all those that a file could name.
pub fn unwanted(config: &Config, to: &Connection, key: &[u8]) -> Option<String> {
    let to = Some(to);
    let Some((kind, rest)) = field(key) else {
        return Some("malformed key".into());
    };
    if !config.says_yes("pubkeyauthentication", to) {
        return Some("PubkeyAuthentication is no".into());
    }
    // An RSA key is allowed with both of its signatures or with neither.
    let algorithm: &[u8] = if kind == b"ssh-rsa" {
        b"rsa-sha2-256"
    } else {
        kind
    };
    if !patterns::list(config.word("pubkeyacceptedalgorithms", to), algorithm) {
        return Some(format!(
            "key type {} is not in PubkeyAcceptedAlgorithms",
            shown(kind)
        ));
    }
    if kind == b"ssh-rsa" {
        let modulus = field(rest).and_then(|(_, rest)| field(rest));
        let bits = modulus.map_or(0, |(number, _)| length(number));
        let least = config.number("requiredrsasize", to) as usize;
        if bits < least {
            return Some(format!("RSA key of {bits} bits is under RequiredRSASize"));
        }
    }
    let file = config.given("revokedkeys", to)?;
    let path = Path::new(OsStr::from_bytes(file));
    let revoked = match read(path) {
        Ok(text) => text,
        // Without the list any key could be one of it.
        Err(why) => return Some(format!("cannot read the revoked keys: {why}")),
    };
    for known in keys(&revoked) {
        match known {
            Some(known) if known == key => return Some("key is revoked".into()),
            Some(_) => {}
            None => return Some(format!("{}: a line is not a key", path.display())),
        }
    }
    None
}
/// The bits of a number, without the zeros in front.
fn length(number: &[u8]) -> usize {
    let digits = number.iter().position(|b| *b != 0);
    digits.map_or(0, |at| {
        (number.len() - at) * 8 - number[at].leading_zeros() as usize
    })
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
        // The original takes the name of a group from a line like dev's too.
        let text = b"staff:x:50:\ndev:*:60:bob,\nwheel:x:10:\n";
        assert_eq!(crate::file::group_names(text, &[50, 60]), bob().groups);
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
        let kind = String::from_utf8_lossy(field(key).unwrap().0).into_owned();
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
            (found, log.len())
        };
        assert_eq!(finds("", &key), (true, 0));
        assert_eq!(finds("", &other), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile none", &key), (false, 0));
        assert_eq!(finds("AuthorizedKeysFile %u.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %h/*.keys", &other), (true, 0));
        assert_eq!(finds("AuthorizedKeysFile %x", &other), (false, 1));
        assert_eq!(finds("AuthorizedKeysFile link", &other), (false, 1));
        // With an option in front a key is not one to use without it.
        let limited = format!("command=\"x\" {}", line(&key));
        fs::write(dir.join("limited"), limited).unwrap();
        assert_eq!(finds("AuthorizedKeysFile limited", &key), (false, 0));
        mode("bob.keys", 0o664);
        assert_eq!(finds("AuthorizedKeysFile bob.keys", &other), (false, 1));
        mode(".ssh", 0o777);
        assert_eq!(finds("", &key), (false, 1));

        let refused = |text: &str, key: &[u8]| unwanted(&config(text), &bob(), key).is_some();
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
        let refused = |text: &str, key: &[u8]| unwanted(&config(text), &bob(), key).is_some();
        assert!(!refused("", &small) && !refused("", &ed));
        assert!(!refused("RequiredRSASize 2048", &small));
        assert!(refused("RequiredRSASize 2049", &small));
        assert!(!refused("RequiredRSASize 2049", &ed));
        assert!(refused("PubkeyAuthentication no", &ed));
        assert!(refused("PubkeyAcceptedAlgorithms ssh-ed25519", &small));
        assert!(refused("PubkeyAcceptedAlgorithms rsa-sha2-*", &ed));
        assert!(refused("Match User bob\nPubkeyAuthentication no", &ed));
        assert!(!refused("Match User al\nPubkeyAuthentication no", &ed));
        assert!(refused("", b"\0\0"));
    }
}
