//! Credential caches that are not in files: those that a daemon keeps (KCM), and those in the
//! keyrings of Linux (KEYRING). MIT's documentation describes the names of both under "ccache
//! types", and the page of SSSD about KCM says how a client reaches the daemon. What the
//! messages and the keys hold was found out by watching kinit, kvno, and klist: tickets and
//! names have the form of a cache file of version 4.
use crate::{
    cache::{Cache, Reader},
    Error,
};
use bu_sys::keyring;
use std::{
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    path::Path,
    time::Duration,
};

/// Where the daemon listens, unless krb5.conf says otherwise.
pub(crate) const SOCKET: &str = "/var/run/.heim_org.h5l.kcm-socket";

// What a client can ask the daemon.
const OWNER: u16 = 0x08;
const TICKETS: u16 = 0x09;
const TICKET: u16 = 0x0a;
const CACHES: u16 = 0x12;
const NAME: u16 = 0x13;
const USUAL: u16 = 0x14;
const AHEAD: u16 = 0x16;
/// All tickets at once, which an older daemon does not know.
const ALL_TICKETS: u16 = 0x32c9;

/// How long the daemon can take for an answer.
const PATIENCE: Duration = Duration::from_secs(10);
/// No answer is larger. A user has a few tickets of some kilobytes each.
const MOST: u32 = 10 << 20;

pub(crate) struct Daemon<S>(S);
impl<S: Read + Write> Daemon<S> {
    /// One question about the cache of a name. None says that the daemon has no answer.
    fn ask(&mut self, what: u16, about: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let size = (about.len() + 4) as u32;
        // The version of the protocol is 2.0.
        let head = [&size.to_be_bytes()[..], &[2, 0], &what.to_be_bytes()].concat();
        self.0.write_all(&[&head, about].concat())?;
        self.0.flush()?;
        // The size of the rest, and whether the daemon could do anything with the question.
        let mut long = || {
            let mut bytes = [0; 4];
            self.0.read_exact(&mut bytes)?;
            io::Result::Ok(u32::from_be_bytes(bytes))
        };
        let (size, trouble) = (long()?, long()?);
        if size > MOST {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut answer = Vec::new();
        Read::by_ref(&mut self.0)
            .take(size.into())
            .read_to_end(&mut answer)?;
        if answer.len() < size as usize {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        // Then how the question went, and the answer.
        let good = trouble == 0 && answer.starts_with(&[0; 4]);
        Ok(good.then(|| answer.split_off(4)))
    }
    fn cache(&mut self, name: &[u8]) -> io::Result<Option<Cache>> {
        let name = [name, b"\0"].concat();
        let owner = self.ask(OWNER, &name)?;
        let Some(owner) = owner.and_then(|bytes| Reader::new(&bytes).principal()) else {
            return Ok(None);
        };
        let mut cache = Cache {
            owner,
            ..Cache::default()
        };
        if let Some(&[a, b, c, d]) = self.ask(AHEAD, &name)?.as_deref() {
            cache.ahead = i32::from_be_bytes([a, b, c, d]).into();
        }
        if let Some(all) = self.ask(ALL_TICKETS, &name)? {
            let mut reader = Reader::new(&all);
            for _ in 0..reader.long().unwrap_or(0) {
                let Some(bytes) = reader.data() else {
                    break;
                };
                cache.add(Reader::new(bytes).ticket());
            }
            return Ok(Some(cache));
        }
        let all = self.ask(TICKETS, &name)?.unwrap_or_default();
        for number in all.chunks_exact(16) {
            let bytes = self.ask(TICKET, &[&name, number].concat())?;
            cache.add(bytes.and_then(|bytes| Reader::new(&bytes).ticket()));
        }
        Ok(Some(cache))
    }
    /// The cache of a name, or all of them, the usual one first.
    pub(crate) fn caches(&mut self, name: &[u8]) -> io::Result<Vec<Cache>> {
        if !name.is_empty() {
            return Ok(self.cache(name)?.into_iter().collect());
        }
        let text = |mut bytes: Vec<u8>| {
            bytes.pop_if(|last| *last == 0);
            bytes
        };
        let mut names: Vec<_> = self.ask(USUAL, b"")?.into_iter().map(text).collect();
        let others = self.ask(CACHES, b"")?.unwrap_or_default();
        for number in others.chunks_exact(16) {
            let name = self.ask(NAME, number)?.map(text);
            names.extend(name.filter(|name| names.first() != Some(name)));
        }
        let mut caches = Vec::new();
        for name in names {
            caches.extend(self.cache(&name)?);
        }
        Ok(caches)
    }
}
/// The caches of the daemon at a socket.
pub(crate) fn daemon(socket: &Path, name: &[u8]) -> Result<Vec<Cache>, Error> {
    let found = UnixStream::connect(socket).and_then(|stream| {
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_write_timeout(Some(PATIENCE))?;
        Daemon(stream).caches(name)
    });
    let caches = found.map_err(|error| {
        let (socket, reason) = (socket.display(), bu_sys::errno::reason(&error));
        Error::Failed(format!(
            "no daemon with credential caches (KCM) answers at {socket}: {reason}"
        ))
    })?;
    match caches.is_empty() {
        true => Err(Error::Without),
        false => Ok(caches),
    }
}

/// The parts of a name behind `KEYRING:`.
#[derive(Debug, PartialEq, Eq)]
struct Place<'a> {
    /// The keyring that has the collection: session, user, process, thread, persistent, or
    /// nothing for a name of the oldest form.
    anchor: &'a [u8],
    collection: &'a [u8],
    /// One cache alone.
    cache: Option<&'a [u8]>,
}
impl<'a> Place<'a> {
    fn read(name: &'a [u8]) -> Self {
        let mut parts = name.splitn(3, |byte| *byte == b':');
        let first = parts.next().unwrap_or_default();
        let Some(collection) = parts.next() else {
            return Self {
                anchor: b"",
                collection: first,
                cache: None,
            };
        };
        Self {
            anchor: first,
            collection,
            cache: parts.next().filter(|name| !name.is_empty()),
        }
    }
}
/// The caches in the keyrings of this process, its user, or its session.
pub(crate) fn keyrings(name: &[u8]) -> Result<Vec<Cache>, Error> {
    let place = Place::read(name);
    let special = match place.anchor {
        b"" | b"legacy" | b"session" => Ok(keyring::SESSION_RING),
        // Only a process that has a keyring can read what is in it.
        b"user" => keyring::hold(keyring::USER_RING).map(|()| keyring::USER_RING),
        b"process" => Ok(keyring::PROCESS),
        b"thread" => Ok(keyring::THREAD),
        b"persistent" => {
            let text = std::str::from_utf8(place.collection).unwrap_or("?");
            let user = match text {
                "" => bu_sys::user_ids().0,
                text => text.parse().map_err(|_| Error::Without)?,
            };
            keyring::persistent(user)
        }
        _ => return Err(Error::Without),
    };
    let title = match place.anchor {
        b"persistent" => b"_krb".to_vec(),
        _ => [b"_krb_", place.collection].concat(),
    };
    let ring = special.and_then(|special| {
        let find = |title: &[u8]| keyring::find(special, "keyring", title);
        find(&title).or_else(|error| match (place.anchor, place.cache) {
            // A cache of the oldest form is not in a collection.
            (b"" | b"legacy", None) => find(place.collection).map_err(|_| error),
            _ => Err(error),
        })
    });
    let ring = match ring {
        Ok(ring) => ring,
        Err(error) if error.kind() == io::ErrorKind::Unsupported => {
            return Err(Error::Refused(
                "this system has no keyrings for a credential cache of the type KEYRING".into(),
            ))
        }
        Err(_) => return Err(Error::Without),
    };
    let caches = collection(ring, place.cache);
    match caches.is_empty() {
        true => Err(Error::Without),
        false => Ok(caches),
    }
}
/// The keys of a keyring: the number of each, its type, and its name.
fn keys(ring: i32) -> Vec<(i32, String, Vec<u8>)> {
    let bytes = keyring::read(ring).unwrap_or_default();
    let numbers = bytes.chunks_exact(4).map(|part| {
        let part = part.try_into().expect("each part has four bytes");
        i32::from_ne_bytes(part)
    });
    // One that ended since is no longer there.
    numbers
        .filter_map(|key| {
            keyring::describe(key)
                .ok()
                .map(|(kind, name)| (key, kind, name))
        })
        .collect()
}
/// The caches in a collection, the one that kswitch chose first, or the one of a name.
fn collection(ring: i32, name: Option<&[u8]>) -> Vec<Cache> {
    let all = keys(ring);
    let is_cache = all.iter().any(|(_, _, name)| name == b"__krb5_princ__");
    if is_cache {
        return of_keys(all).into_iter().collect();
    }
    let first = all
        .iter()
        .find(|(_, _, name)| name == b"krb_ccache:primary");
    let first = first.and_then(|(key, ..)| keyring::read(*key).ok());
    let first = first.as_deref().and_then(primary).unwrap_or_default();
    let mut rings: Vec<_> = all
        .into_iter()
        .filter(|(_, kind, own)| kind == "keyring" && name.is_none_or(|name| name == own))
        .collect();
    rings.sort_by_key(|(_, _, own)| *own != first);
    rings
        .into_iter()
        .filter_map(|(key, ..)| of_keys(keys(key)))
        .collect()
}
/// The name of the cache that comes first: 1 for the version, and then its size and itself.
fn primary(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = Reader::new(bytes);
    (reader.long()? == 1).then_some(())?;
    reader.data().map(<[u8]>::to_vec)
}
/// The cache whose keys these are.
fn of_keys(keys: Vec<(i32, String, Vec<u8>)>) -> Option<Cache> {
    let parts = keys.into_iter().filter(|(_, kind, _)| kind != "keyring");
    let parts = parts.filter_map(|(key, _, name)| Some((name, keyring::read(key).ok()?)));
    of_parts(parts)
}
fn of_parts(parts: impl Iterator<Item = (Vec<u8>, Vec<u8>)>) -> Option<Cache> {
    let mut cache = Cache::default();
    let mut owner = None;
    for (name, bytes) in parts {
        let mut reader = Reader::new(&bytes);
        match &name[..] {
            b"__krb5_princ__" => owner = reader.principal(),
            b"__krb5_time_offsets__" => {
                cache.ahead = reader.long().map_or(0, |ahead| (ahead as i32).into());
            }
            _ => cache.add(reader.ticket()),
        }
    }
    cache.owner = owner?;
    Some(cache)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cache, fixture::Realm, Principal};
    use std::{collections::VecDeque, thread};

    #[test]
    fn names_of_keyrings() {
        let place = |name: &'static str| {
            let place = Place::read(name.as_bytes());
            let text = |bytes| std::str::from_utf8(bytes).unwrap();
            (
                text(place.anchor),
                text(place.collection),
                place.cache.map(text),
            )
        };
        assert_eq!(place("one"), ("", "one", None));
        assert_eq!(place("persistent:1000"), ("persistent", "1000", None));
        assert_eq!(place("session:a:b:c"), ("session", "a", Some("b:c")));
        assert_eq!(primary(b"\0\0\0\x01\0\0\0\x03two").unwrap(), b"two");
        assert!(primary(b"\0\0\0\x02\0\0\0\x03two").is_none());
        assert!(primary(b"\0\0\0\x01\0\0\0\x04two").is_none());
    }

    /// The parts of a cache file: its owner, and its one ticket.
    fn parts(realm: &str, user: &str) -> (Vec<u8>, Vec<u8>) {
        let realm = Realm {
            name: realm.into(),
            services: Default::default(),
            others: Default::default(),
        };
        let bytes = realm.cache(user);
        let cache = cache::read(&bytes).unwrap();
        let size = bytes
            .windows(user.len())
            .position(|w| w == user.as_bytes())
            .unwrap()
            + user.len();
        assert_eq!(cache.tickets.len(), 1);
        (bytes[4..size].to_vec(), bytes[size..].to_vec())
    }

    /// A daemon that has two caches, of which the second is the usual one.
    fn serve(mut stream: UnixStream, is_old: bool, own: Vec<(&'static str, (Vec<u8>, Vec<u8>))>) {
        loop {
            let mut head = [0; 4];
            if stream.read_exact(&mut head).is_err() {
                return;
            }
            let mut body = vec![0; u32::from_be_bytes(head) as usize];
            stream.read_exact(&mut body).unwrap();
            assert_eq!(body[..2], [2, 0]);
            let about = &body[4..];
            let named = own
                .iter()
                .find(|(name, _)| about.starts_with(&[name.as_bytes(), b"\0"].concat()));
            let answer = match (body[3], named) {
                (0x14, _) => Some([own[1].0.as_bytes(), b"\0"].concat()),
                (0x12, _) => Some([[0; 16], [1; 16]].concat()),
                (0x13, _) => Some([own[about[0] as usize].0.as_bytes(), b"\0"].concat()),
                (0x08, Some((_, (owner, _)))) => Some(owner.clone()),
                (0x16, Some(_)) => Some((-60i32).to_be_bytes().to_vec()),
                (0xc9, Some((_, (_, ticket)))) if !is_old => {
                    let size = (ticket.len() as u32).to_be_bytes();
                    Some([&[0, 0, 0, 1], &size, &ticket[..]].concat())
                }
                (0x09, Some(_)) => Some(vec![7; 16]),
                (0x0a, Some((name, (_, ticket)))) => {
                    assert_eq!(about[name.len() + 1..], [7; 16]);
                    Some(ticket.clone())
                }
                _ => None,
            };
            let sent = match answer {
                Some(bytes) => {
                    let size = (bytes.len() as u32 + 4).to_be_bytes();
                    [&size[..], &[0; 8], &bytes].concat()
                }
                None => vec![0, 0, 0, 0, 0x96, 0xc7, 0x3a, 0xc4],
            };
            stream.write_all(&sent).unwrap();
        }
    }
    #[test]
    fn a_daemon_has_the_caches() {
        for is_old in [false, true] {
            let ask = |name: &[u8]| {
                let own = vec![
                    ("0", parts("A.TEST", "alice")),
                    ("0:two", parts("B.TEST", "alice")),
                ];
                let (near, far) = UnixStream::pair().unwrap();
                let server = thread::spawn(move || serve(far, is_old, own));
                let caches = Daemon(near).caches(name).unwrap();
                server.join().unwrap();
                let show = |cache: Cache| {
                    assert_eq!((cache.ahead, cache.tickets.len()), (-60, 1));
                    cache.owner.to_string()
                };
                caches.into_iter().map(show).collect::<Vec<_>>()
            };
            assert_eq!(ask(b""), ["alice@B.TEST", "alice@A.TEST"]);
            assert_eq!(ask(b"0"), ["alice@A.TEST"]);
            assert!(ask(b"none").is_empty());
        }
    }

    /// Says what it was told, and takes everything.
    struct Script(VecDeque<u8>);
    impl Read for Script {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.0.read(buffer)
        }
    }
    impl Write for Script {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    #[test]
    fn damaged_caches() {
        let (owner, ticket) = parts("A.TEST", "alice");
        let answer = |bytes: &[u8]| {
            let size = (bytes.len() as u32 + 4).to_be_bytes();
            [&size[..], &[0; 8], bytes].concat()
        };
        let size = (ticket.len() as u32).to_be_bytes();
        let all = [&[0, 0, 0, 1], &size, &ticket[..]].concat();
        let talk = [answer(&owner), answer(&[0; 4]), answer(&all)].concat();
        let whole = Daemon(Script(talk.clone().into())).caches(b"0").unwrap();
        assert_eq!(whole[0].tickets.len(), 1);
        bu_damage::run("kcm", 20_000, 1 << 20, &[talk], |bytes| {
            let _ = Daemon(Script(bytes.to_vec().into())).caches(b"0");
        });
        bu_damage::run("keyring", 20_000, 1 << 20, &[owner, ticket], |bytes| {
            let name = |text: &[u8]| (text.to_vec(), bytes.to_vec());
            let parts = [
                name(b"__krb5_princ__"),
                name(b"__krb5_time_offsets__"),
                name(b"x"),
            ];
            let _ = of_parts(parts.into_iter());
            let _ = primary(bytes);
        });
    }

    #[test]
    fn keys_are_a_cache() {
        let (owner, ticket) = parts("A.TEST", "alice");
        let parts = [("__krb5_princ__", owner), ("krbtgt/A.TEST@A.TEST", ticket)];
        let parts = parts
            .into_iter()
            .map(|(name, bytes)| (name.as_bytes().to_vec(), bytes));
        let cache = of_parts(parts).unwrap();
        assert_eq!(cache.owner, Principal::new(1, b"A.TEST", &[b"alice"]));
        assert_eq!(cache.tickets[0].server.to_string(), "krbtgt/A.TEST@A.TEST");
    }
}
