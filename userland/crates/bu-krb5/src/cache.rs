//! Credential caches as files, which MIT's documentation describes under "Credential
//! cache file format". Versions 3 and 4 are read, which is what every program since
//! 1996 writes.
use crate::{conf::Conf, kept, Error, Principal, Ticket};
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, path::Path};

/// The realm of entries that are no tickets.
const NOTES: &[u8] = b"X-CACHECONF:";

/// What a cache holds.
#[derive(Clone, Debug, Default)]
pub struct Cache {
    /// Whose it is.
    pub owner: Principal,
    /// How far the clock of the realm is ahead of this one, in seconds.
    pub ahead: i64,
    pub tickets: Vec<Ticket>,
    /// The realm whose ticket-granting ticket is the first one to use, if it is not
    /// that of the owner.
    pub start: Option<Vec<u8>>,
}

impl Cache {
    /// Take an entry, which is a ticket or a note about the others.
    pub(crate) fn add(&mut self, ticket: Option<Ticket>) {
        let Some(ticket) = ticket else {
            return;
        };
        if ticket.server.realm != NOTES {
            self.tickets.push(ticket);
        } else if matches!(ticket.server.names.get(1), Some(name) if name == b"start_realm") {
            self.start = Some(ticket.bytes);
        }
    }
}

pub(crate) struct Reader<'a> {
    bytes: &'a [u8],
    version: u8,
}
impl<'a> Reader<'a> {
    /// For one part of a cache of version 4.
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, version: 4 }
    }
    pub(crate) fn take(&mut self, size: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.bytes.split_at_checked(size)?;
        self.bytes = rest;
        Some(part)
    }
    /// Bytes with their size in 16 bits, as a keytab has them.
    pub(crate) fn short(&mut self) -> Option<&'a [u8]> {
        let size = self.word()?;
        self.take(size.into())
    }
    pub(crate) fn word(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    pub(crate) fn long(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    pub(crate) fn data(&mut self) -> Option<&'a [u8]> {
        let size = self.long()? as usize;
        self.take(size)
    }
    pub(crate) fn principal(&mut self) -> Option<Principal> {
        let kind = self.long()?;
        let count = self.long()? as usize;
        let realm = self.data()?.to_vec();
        // Each name has four bytes at least, so a false count ends soon.
        let names = (0..count).map(|_| self.data().map(<[u8]>::to_vec));
        Some(Principal {
            kind,
            realm,
            names: names.collect::<Option<_>>()?,
        })
    }
    pub(crate) fn ticket(&mut self) -> Option<Ticket> {
        let (client, server) = (self.principal()?, self.principal()?);
        let kind = self.word()?;
        if self.version == 3 {
            self.word()?;
        }
        let key = (kind.into(), self.data()?.to_vec());
        self.long()?;
        let (start, end) = (self.long()?.into(), self.long()?.into());
        let renew = Some(self.long()?.into()).filter(|until| *until > 0);
        self.take(1)?;
        let flags = self.long()?;
        // Addresses, and what the realm says about the owner.
        for _ in 0..2 {
            for _ in 0..self.long()? {
                self.word()?;
                self.data()?;
            }
        }
        let bytes = self.data()?.to_vec();
        self.data()?;
        Some(Ticket {
            client,
            server,
            key,
            start,
            end,
            renew,
            flags,
            bytes,
        })
    }
}
/// Read a cache.
pub fn read(bytes: &[u8]) -> Option<Cache> {
    let (&[5, version @ (3 | 4)], bytes) = bytes.split_first_chunk()? else {
        return None;
    };
    let mut reader = Reader { bytes, version };
    let mut cache = Cache::default();
    if version == 4 {
        let size = reader.word()?.into();
        let bytes = reader.take(size)?;
        let mut head = Reader { bytes, version };
        while !head.bytes.is_empty() {
            let (tag, size) = (head.word()?, head.word()?.into());
            if let (1, &[a, b, c, d, ..]) = (tag, head.take(size)?) {
                cache.ahead = i32::from_be_bytes([a, b, c, d]).into();
            }
        }
    }
    cache.owner = reader.principal()?;
    while !reader.bytes.is_empty() {
        cache.add(Some(reader.ticket()?));
    }
    Some(cache)
}

/// The caches at a name such as `FILE:/tmp/krb5cc_1000`, the one to prefer first.
pub fn find(name: &[u8], conf: &Conf) -> Result<Vec<Cache>, Error> {
    let (kind, rest) = match name.iter().position(|b| *b == b':') {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (&b"FILE"[..], name),
    };
    let file = |path: &Path| -> Result<Cache, Error> {
        let bytes = fs::read(path).map_err(|_| Error::Without)?;
        read(&bytes).ok_or(Error::Without)
    };
    let path = Path::new(OsStr::from_bytes(rest));
    match kind {
        b"FILE" => Ok(vec![file(path)?]),
        // One file of such a folder.
        b"DIR" if rest.first() == Some(&b':') => {
            Ok(vec![file(Path::new(OsStr::from_bytes(&rest[1..])))?])
        }
        b"DIR" => {
            let first = fs::read(path.join("primary")).unwrap_or_default();
            let first = match first.trim_ascii_end() {
                b"" => b"tkt",
                name => name,
            };
            let folder = fs::read_dir(path).map_err(|_| Error::Without)?;
            let names = folder.filter_map(|entry| Some(entry.ok()?.file_name()));
            let mut names: Vec<_> = names
                .filter(|name| name.as_bytes().starts_with(b"tkt"))
                .collect();
            names.sort_by_key(|name| (name.as_bytes() != first, name.clone()));
            let caches: Vec<_> = names
                .iter()
                .filter_map(|name| file(&path.join(name)).ok())
                .collect();
            if caches.is_empty() {
                return Err(Error::Without);
            }
            Ok(caches)
        }
        b"KCM" => kept::daemon(
            conf.text("kcm_socket").unwrap_or(kept::SOCKET).as_ref(),
            rest,
        ),
        b"KEYRING" => kept::keyrings(rest),
        b"API" | b"MSLSA" => {
            let kind = String::from_utf8_lossy(kind);
            Err(Error::Refused(format!(
                "a credential cache of the type {kind} is not supported, only FILE, DIR, KCM, and KEYRING"
            )))
        }
        _ => Err(Error::Without),
    }
}

/// A file of version 4.
pub fn write(owner: &Principal, tickets: &[Ticket]) -> Vec<u8> {
    let long = |n: usize| (n as u32).to_be_bytes();
    let data = |bytes: &[u8]| [&long(bytes.len()), bytes].concat();
    let principal = |p: &Principal| {
        let names: Vec<u8> = p.names.iter().flat_map(|name| data(name)).collect();
        let head = [p.kind.to_be_bytes(), long(p.names.len())].concat();
        [head, data(&p.realm), names].concat()
    };
    let mut out = vec![5, 4, 0, 0];
    out.extend(principal(owner));
    for ticket in tickets {
        out.extend(principal(&ticket.client));
        out.extend(principal(&ticket.server));
        out.extend((ticket.key.0 as u16).to_be_bytes());
        out.extend(data(&ticket.key.1));
        let renew = ticket.renew.unwrap_or(0);
        for time in [ticket.start, ticket.start, ticket.end, renew] {
            out.extend((time as u32).to_be_bytes());
        }
        out.push(0);
        out.extend(ticket.flags.to_be_bytes());
        out.extend([0; 8]);
        out.extend(data(&ticket.bytes));
        out.extend(data(b""));
    }
    out
}
