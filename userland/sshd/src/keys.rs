//! Host key files: private keys without a password, in the format of OpenSSH or in PEM. A file
//! has to be the server's alone, and both halves of its key have to belong together. With
//! HostKeyAgent, an agent can have the private halves.
use crate::{
    config::{Settings, Task},
    file::Config,
    log, Exit,
};
#[cfg(any(
    target_os = "linux",
    target_os = "freebsd",
    target_os = "breenix",
    test
))]
pub use bu_ssh::key::encode;
pub use bu_ssh::key::{fingerprint, title as kind};
pub use bu_ssh::rsa_bits;
use bu_ssh::{
    certificate::Certificate, config::shown, key::lines, log::debug, sealed, serve::Signer, Shut,
};
use std::{
    fs,
    io::Read,
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::Arc,
};

/// The keys of a server for which nothing names one.
pub const DEFAULT_HOST_KEYS: [&str; 3] = [
    "/etc/ssh/ssh_host_rsa_key",
    "/etc/ssh/ssh_host_ecdsa_key",
    "/etc/ssh/ssh_host_ed25519_key",
];

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub struct Key {
    pub path: PathBuf,
    pub key: Signer,
}

/// The keys that loaded.
#[cfg_attr(target_os = "macos", allow(dead_code))]
pub struct Loaded {
    pub keys: Vec<Key>,
    /// Nothing names a key, and the server may make one on its first start.
    #[cfg_attr(not(target_os = "breenix"), allow(dead_code))]
    pub generate: bool,
}

/// Why a file gives no key. The log has more about it, if there is more.
enum Miss {
    /// The key is there, and too short.
    Short,
    /// The private key cannot be read, and an agent can still have it.
    Unread,
}

/// The key in a file, whose text does not stay in memory.
fn read(path: PathBuf, mut text: Vec<u8>, least: usize) -> Result<Key, Miss> {
    let key = bu_ssh::Key::read(&text, None);
    bu_sys::wipe(&mut text);
    let why: &[u8] = match key {
        Ok(key) if rsa_bits(key.public()).is_some_and(|bits| bits < least) => {
            return Err(short(&path));
        }
        Ok(key) => {
            let key = Signer::Own(Arc::new(key));
            return Ok(Key { path, key });
        }
        Err(Shut::Locked | Shut::Sealed) => b"incorrect passphrase supplied to decrypt private key",
        Err(Shut::Form | Shut::Kind) => b"invalid format",
    };
    Err(unable(&path, why))
}

fn short(path: &Path) -> Miss {
    let name = path.as_os_str().as_bytes();
    log(
        &[&[b"main: Host key ", name, b": Invalid key length"].concat()],
        0,
    );
    Miss::Short
}

/// The certificate of each key, from the files of HostCertificate. The log has those files that
/// give none.
pub fn certificates(config: &Config, keys: &[Signer]) -> Vec<Option<Vec<u8>>> {
    let mut found = vec![None; keys.len()];
    let files = config.every("hostcertificate", None).into_iter().flatten();
    for file in files.filter(|file| *file != b"none") {
        let said = |what: &[u8], why: &[u8]| {
            log(&[&[what, shown(file).as_bytes(), why].concat()], 0);
        };
        let text = match fs::read(bu_sys::os_str(file)) {
            Ok(text) => text,
            Err(e) => {
                let why = format!("\": {}", bu_diag::file_error(&e));
                said(b"Could not load host certificate \"", why.as_bytes());
                continue;
            }
        };
        let line = text.split(|b| *b == b'\n').next().unwrap_or_default();
        let own = bu_ssh::key::line(line);
        let own = own.filter(|own| Certificate::is(own));
        let own = own.and_then(|own| Some((Certificate::read(&own).ok()?.key, own)));
        let Some((key, own)) = own else {
            said(b"Certificate file is not a certificate: ", b"");
            continue;
        };
        match keys.iter().position(|known| known.public() == key) {
            Some(at) => found[at] = Some(own),
            None => said(b"No matching private key for certificate: ", b""),
        }
    }
    found
}

pub fn absolute(path: &Path) -> PathBuf {
    match std::env::current_dir() {
        Ok(dir) if path.is_relative() => dir.join(path),
        _ => path.to_owned(),
    }
}

fn unable(path: &Path, reason: &[u8]) -> Miss {
    let name = path.as_os_str().as_bytes();
    log(
        &[&[b"Unable to load host key \"", name, b"\": ", reason].concat()],
        0,
    );
    Miss::Unread
}

/// Why a server refuses a key file it holds open, or the directory that
/// holds it: the rules the default key meets. The file must be a regular
/// file that root or the server's own account owns, which no other user may
/// read or write; the directory must be one that only root or that account
/// can write.
fn refusal(
    file: (bool, u32, u32),
    directory: (bool, u32, u32),
    euid: u32,
) -> Option<&'static [u8]> {
    let owned = |owner| owner == 0 || owner == euid;
    let (regular, owner, mode) = file;
    if !regular {
        return Some(b"not a regular file");
    }
    if !owned(owner) {
        return Some(b"bad ownership");
    }
    if mode & 0o077 != 0 {
        return Some(b"bad permissions");
    }
    let (is_directory, owner, mode) = directory;
    if !is_directory || !owned(owner) || mode & 0o022 != 0 {
        return Some(b"bad directory permissions");
    }
    None
}

/// Read a key the server is to use. The file is opened once, without
/// following a symbolic link, and checked and read through that one
/// descriptor, so no other file can take its place between the two. The
/// open does not wait, so a FIFO put in the key's place is refused as not a
/// regular file rather than holding the server's start.
fn load_serving(path: PathBuf, least: usize) -> Result<Key, Miss> {
    let opened = fs::OpenOptions::new()
        .read(true)
        .custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32)
        .open(&path);
    let (Ok(mut file), Some(parent)) = (opened, path.parent()) else {
        return Err(Miss::Unread);
    };
    let (Ok(metadata), Ok(holder)) = (file.metadata(), fs::metadata(parent)) else {
        return Err(Miss::Unread);
    };
    let facts = |m: &fs::Metadata, kind: bool| (kind, m.uid(), m.mode());
    if let Some(reason) = refusal(
        facts(&metadata, metadata.file_type().is_file()),
        facts(&holder, holder.is_dir()),
        bu_sys::user_ids().1,
    ) {
        return Err(unable(&path, reason));
    }
    // Room for the file at its checked size, so reading it does not grow
    // the buffer and leave an unwiped copy of the key behind.
    let size = usize::try_from(metadata.len()).unwrap_or(0);
    let mut text = Vec::with_capacity(size.saturating_add(1));
    if file.read_to_end(&mut text).is_err() {
        return Err(Miss::Unread);
    }
    read(path, text, least)
}

/// Read one key file, reporting why it cannot serve as a host key. A server
/// that is to use the key holds it to the default key's rules; -t reports
/// what the reference reports.
fn load(path: &Path, serving: bool, least: usize) -> Result<Key, Miss> {
    let path = absolute(path);
    if serving {
        return load_serving(path, least);
    }
    let Ok(metadata) = fs::metadata(&path) else {
        return Err(Miss::Unread);
    };
    if metadata.uid() == bu_sys::user_ids().1 && metadata.mode() & 0o077 != 0 {
        let border = [b'@'; 59];
        let mode = format!("Permissions {:04o} for '", metadata.mode() & 0o777);
        log(
            &[
                &border,
                b"@         WARNING: UNPROTECTED PRIVATE KEY FILE!          @",
                &border,
                &[
                    mode.as_bytes(),
                    path.as_os_str().as_bytes(),
                    b"' are too open.",
                ]
                .concat(),
                b"It is required that your private key files are NOT accessible by others.",
                b"This private key will be ignored.",
            ],
            0,
        );
        return Err(unable(&path, b"bad permissions"));
    }
    let Ok(text) = fs::read(&path) else {
        return Err(Miss::Unread);
    };
    read(path, text, least)
}

/// The socket of HostKeyAgent, if an agent answers there. The log has why none does. The path is
/// an absolute one, because each connection goes there again after the server left its folder. So
/// it is that one which has to be short enough for a socket.
fn agent(config: &Config) -> Option<Arc<PathBuf>> {
    let named = config.given("hostkeyagent", None)?;
    let socket = match named {
        b"SSH_AUTH_SOCK" => std::env::var_os("SSH_AUTH_SOCK").unwrap_or_default(),
        socket => bu_sys::os_str(socket).to_owned(),
    };
    let away = |name: &[u8], why: &str| {
        log(
            &[format!("Could not connect to agent \"{}\": {why}", shown(name)).as_bytes()],
            0,
        );
        None
    };
    if socket.is_empty() {
        return away(named, "agent not present");
    }
    let socket = absolute(Path::new(&socket));
    let name = socket.as_os_str().as_bytes();
    match UnixStream::connect(&socket) {
        // The system was not asked.
        Err(error) if error.raw_os_error().is_none() => {
            away(name, "the absolute path is too long for a socket")
        }
        Err(error) => away(name, &bu_diag::file_error(&error)),
        Ok(_) => Some(Arc::new(socket)),
    }
}
/// The public half of a key whose private half an agent has: in the file, which can be a public key
/// or a private one with a passphrase, or in the file with `.pub` after its name.
fn public(path: &Path) -> Option<Vec<u8>> {
    let read = |path: &Path| half(path, |text| line(text).or_else(|| sealed::public(text)));
    read(path).or_else(|| read(&beside(path)))
}
/// Whether the file has a public key, which everyone may read.
fn is_public(path: &Path) -> bool {
    half(path, line).is_some()
}
fn line(text: &[u8]) -> Option<Vec<u8>> {
    lines(text).next().and_then(bu_ssh::key::line)
}
/// What `find` finds in a plain file, whose text does not stay in memory.
fn half(path: &Path, find: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Option<Vec<u8>> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut text = fs::read(path).ok()?;
    let found = find(&text);
    bu_sys::wipe(&mut text);
    found
}
fn beside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".pub");
    name.into()
}

pub fn load_all(settings: &Settings) -> Result<Loaded, Exit> {
    let named = settings.key_files();
    let serving = settings.task == Task::Serve;
    let generate = cfg!(target_os = "breenix") && named.is_none() && serving;
    let least = settings.config.values("requiredrsasize", None);
    let least = least.and_then(|v| std::str::from_utf8(&v[0]).ok()?.parse().ok());
    let least = least.unwrap_or(0);
    let agent = agent(&settings.config);
    let held = |path: &Path| {
        let (agent, public) = (agent.clone()?, public(path)?);
        if rsa_bits(&public).is_some_and(|bits| bits < least) {
            return Some(Err(short(path)));
        }
        let (path, key) = (path.to_owned(), Signer::agent(agent, public)?);
        Some(Ok(Key { path, key }))
    };
    // As in the original, a private key that the server can read needs no agent.
    let load = |path: &Path| {
        let own = match is_public(path) {
            // The original says of one that others can read that this private key is unprotected.
            true if agent.is_some() => Err(Miss::Unread),
            true => Err(unable(
                &absolute(path),
                b"a public key needs a HostKeyAgent that answers",
            )),
            false => load(path, serving, least),
        };
        let found = match own {
            Err(Miss::Unread) => held(path).unwrap_or(own),
            own => own,
        };
        if let Err(Miss::Unread) = found {
            let name = absolute(path);
            log(
                &[&[b"Unable to load host key: ", name.as_os_str().as_bytes()].concat()],
                0,
            );
        }
        found.ok()
    };
    let keys: Vec<Key> = match named {
        Some(named) => named.iter().filter_map(|path| load(path)).collect(),
        // One that was never made is no error while there is another.
        None => {
            let usual = DEFAULT_HOST_KEYS.iter().map(Path::new);
            let there = |path: &&Path| path.exists() || agent.is_some() && beside(path).exists();
            let made = usual.filter(there);
            // The server looks after the last one itself where it makes it.
            let own = made.filter(|path| !generate || !path.ends_with("ssh_host_ed25519_key"));
            own.filter_map(load).collect()
        }
    };
    // A server looks for the certificates once it has all of its keys.
    if !serving {
        let own: Vec<_> = keys.iter().map(|own| own.key.clone()).collect();
        certificates(&settings.config, &own);
    }
    for (at, own) in keys.iter().enumerate() {
        let public = own.key.public();
        debug(&format!(
            "private host key #{at}: {} {}",
            kind(public),
            fingerprint(public)
        ));
    }
    let loaded = Loaded { keys, generate };
    if loaded.keys.is_empty() && !generate {
        return Err(log(&[b"sshd: no hostkeys available -- exiting."], 1));
    }
    Ok(loaded)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use bu_ssh::wire::Put;

    /// A key file in the format of OpenSSH, with one half changed for `whole` false.
    fn key(whole: bool) -> Vec<u8> {
        let seed = [0x22; 32];
        let public = bu_cipher::edwards::Name::Ed25519.public(&seed);
        let mut blob = Vec::new();
        blob.string(b"ssh-ed25519");
        blob.string(&public);
        if !whole {
            blob[30] ^= 1;
        }
        let mut private = vec![7; 8];
        private.string(b"ssh-ed25519");
        private.string(&public);
        private.string(&[&seed[..], &public].concat());
        private.string(b"test");
        private.extend(1..=(8 - private.len() as u8 % 8) % 8);
        let mut body = b"openssh-key-v1\0".to_vec();
        body.string(b"none");
        body.string(b"none");
        body.string(b"");
        body.number(1);
        body.string(&blob);
        body.string(&private);
        let mut text = b"-----BEGIN OPENSSH PRIVATE KEY-----\n".to_vec();
        for line in encode(&body).chunks(70) {
            text.extend_from_slice(line);
            text.push(b'\n');
        }
        text.extend_from_slice(b"-----END OPENSSH PRIVATE KEY-----\n");
        text
    }

    #[test]
    fn a_key_is_read_when_its_halves_belong_together() {
        let read = |text: &[u8]| read("k".into(), text.to_vec(), 0).ok();
        assert!(read(&key(false)).is_none());
        assert!(read(b"garbage\n").is_none());
        let key = read(&key(true)).unwrap().key;
        assert_eq!(kind(key.public()), "ED25519");
        let expected = [
            &b"SHA256:"[..],
            &encode(&bu_cipher::hash(256, key.public())),
        ]
        .concat();
        let expected = String::from_utf8(expected).unwrap();
        assert_eq!(fingerprint(key.public()), expected.trim_end_matches('='));
    }

    /// The public half that goes with an agent, as the original finds it.
    #[test]
    fn a_public_half_is_in_the_file_or_beside_it() {
        let file = std::env::temp_dir().join(format!("sshd-public-{}", std::process::id()));
        let own = read("k".into(), key(true), 0)
            .ok()
            .unwrap()
            .key
            .public()
            .to_vec();
        let line = [b"ssh-ed25519 ", &encode(&own)[..], b" test\n"].concat();
        for (text, there) in [
            (Some(key(true)), None),
            (Some(line.clone()), None),
            // One with a passphrase in PEM says nothing about its public half.
            (
                Some(b"-----BEGIN RSA PRIVATE KEY-----\n".to_vec()),
                Some(&line),
            ),
            (None, Some(&line)),
        ] {
            let _ = (fs::remove_file(&file), fs::remove_file(beside(&file)));
            text.map(|text| fs::write(&file, text).unwrap());
            assert_eq!(public(&file).is_some(), there.is_none());
            there.map(|line| fs::write(beside(&file), line).unwrap());
            assert_eq!(public(&file).as_ref(), Some(&own));
            assert!(is_public(&beside(&file)) || there.is_none());
        }
        // The key that the server reads itself is none.
        fs::write(&file, key(true)).unwrap();
        assert!(!is_public(&file));
        fs::remove_file(&file).unwrap();
        fs::remove_file(beside(&file)).unwrap();
    }

    /// Each connection goes to the agent by the absolute path, whatever is short enough here.
    #[test]
    fn an_agent_is_good_only_where_connections_find_it() {
        use std::os::unix::net::UnixListener;
        let folder = std::env::temp_dir().join(format!("sshd-agent-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("s");
        let _listener = UnixListener::bind(&socket).unwrap();
        let at = |path: &Path| {
            let line = format!("HostKeyAgent {}\n", path.display());
            agent(&crate::config::tests::settings(&[], &line).config)
        };
        assert_eq!(at(&socket).as_deref(), Some(&socket));
        assert_eq!(at(&folder.join("none")), None);
        // The way up from the folder of the test and down again is a relative one.
        let depth = std::env::current_dir().unwrap().components().count();
        let relative =
            PathBuf::from("../".repeat(depth - 1)).join(socket.strip_prefix("/").unwrap());
        let whole = absolute(&relative);
        let fits = std::os::unix::net::SocketAddr::from_pathname(&whole).is_ok();
        assert_eq!(at(&relative), fits.then(|| whole.into()));
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_server_refuses_keys_the_default_key_rules_refuse() {
        let euid = 1000;
        let safe_directory = (true, 0, 0o40755);
        let refused = |file, directory| refusal(file, directory, euid);
        assert_eq!(refused((true, 0, 0o100600), safe_directory), None);
        assert_eq!(refused((true, euid, 0o100400), (true, euid, 0o40700)), None);
        // Another account's key, even one only that account can read.
        assert_eq!(
            refused((true, 1001, 0o100600), safe_directory),
            Some(&b"bad ownership"[..])
        );
        assert_eq!(
            refused((true, 0, 0o100644), safe_directory),
            Some(&b"bad permissions"[..])
        );
        assert_eq!(
            refused((true, 0, 0o100660), safe_directory),
            Some(&b"bad permissions"[..])
        );
        assert_eq!(
            refused((false, 0, 0o20600), safe_directory),
            Some(&b"not a regular file"[..])
        );
        // A directory another account can write, or owns, lets it replace the key.
        for directory in [
            (true, 0, 0o41777),
            (true, 0, 0o40775),
            (true, 1001, 0o40700),
        ] {
            assert_eq!(
                refused((true, 0, 0o100600), directory),
                Some(&b"bad directory permissions"[..])
            );
        }
    }

    #[test]
    fn a_server_reads_a_named_key_only_through_a_safe_open() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let mode = |path: &Path, mode| fs::set_permissions(path, fs::Permissions::from_mode(mode));
        let root = std::env::temp_dir().join(format!("sshd-keys-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let directory = root.join("keys");
        fs::create_dir_all(&directory).unwrap();
        mode(&directory, 0o700).unwrap();
        let file = directory.join("host_key");
        fs::write(&file, key(true)).unwrap();
        let load = |path: &Path, serving| load(path, serving, 0);
        mode(&file, 0o600).unwrap();
        assert!(load(&file, true).is_ok_and(|loaded| loaded.path == file));

        let link = directory.join("link");
        symlink(&file, &link).unwrap();
        assert!(load(&link, true).is_err());
        // -t still reads through the link, as the reference does.
        assert!(load(&link, false).is_ok());

        // A FIFO is refused at once, not waited on for a writer.
        let fifo = directory.join("fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap();
        assert!(made.success());
        mode(&fifo, 0o600).unwrap();
        assert!(load(&fifo, true).is_err());

        mode(&file, 0o640).unwrap();
        assert!(load(&file, true).is_err());
        mode(&file, 0o600).unwrap();
        mode(&directory, 0o770).unwrap();
        assert!(load(&file, true).is_err());
        fs::remove_dir_all(&root).unwrap();
    }
}
