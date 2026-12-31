//! The keys of the services on this machine, in a file that MIT's documentation describes
//! under "Keytab file format". Only version 2 is read, which is what every program writes.
use crate::{cache::Reader, conf::Conf, crypt::Key, failed, Error, Principal};
use std::{fs, io::Read, os::unix::fs::MetadataExt, path::Path};

/// A key, and whose it is.
#[derive(Clone, Debug)]
pub struct Entry {
    pub owner: Principal,
    pub key: Key,
    /// When it was written, and the number of the key. The newest key has the highest of both.
    pub age: (u32, u32),
}

/// The keys in a file. Those of kinds that are not supported are left out.
pub fn read(bytes: &[u8]) -> Option<Vec<Entry>> {
    let mut rest = Reader::new(bytes.strip_prefix(&[5, 2])?);
    let mut entries = Vec::new();
    while let Some(size) = rest.long() {
        let size = size.cast_signed();
        let record = rest.take(size.unsigned_abs() as usize);
        // A hole has a size below zero, and nothing comes after one of zero.
        match size {
            0 => break,
            ..0 if record.is_some() => continue,
            _ => {}
        }
        let mut record = Reader::new(record?);
        let count = record.word()?;
        let realm = record.short()?.to_vec();
        let names = (0..count).map(|_| record.short().map(<[u8]>::to_vec));
        let names = names.collect::<Option<_>>()?;
        let kind = record.long()?;
        let (time, number) = (record.long()?, record.take(1)?[0]);
        let sort = record.word()?;
        let bytes = record.short()?;
        // A number above 255 stands after the key.
        let long = record.long().filter(|number| *number != 0);
        let age = (time, long.unwrap_or(number.into()));
        let owner = Principal { kind, realm, names };
        entries.extend(Key::new(sort.into(), bytes).map(|key| Entry { owner, key, age }));
    }
    Some(entries)
}

/// The keys in the file that the environment or the configuration names, or else in
/// /etc/krb5.keytab. No one but its owner and that owner's group may read it, and only root or
/// the user who runs this may own it: with these keys, anyone can sign in as anyone.
pub fn load(conf: &Conf) -> Result<Vec<Entry>, Error> {
    let name = conf.keytab()?;
    let path = match name.split_once(':') {
        Some(("FILE" | "WRFILE", path)) => path,
        Some((kind, _)) if !kind.contains('/') => {
            return Err(Error::Refused(format!(
                "a keytab of the type {kind} is not supported, only FILE"
            )));
        }
        _ => &name,
    };
    let bad = |error| Error::Failed(format!("{path}: {}", bu_diag::file_error(&error)));
    let mut file = fs::File::open(Path::new(path)).map_err(bad)?;
    let about = file.metadata().map_err(bad)?;
    let (_, own) = bu_sys::user_ids();
    if !about.is_file() || about.uid() != 0 && about.uid() != own || about.mode() & 0o027 != 0 {
        return failed(format!(
            "{path} is not used: root has to own it, and others must not be able to read it"
        ));
    }
    let mut bytes = Vec::new();
    const MOST: u64 = 16 << 20;
    file.by_ref()
        .take(MOST)
        .read_to_end(&mut bytes)
        .map_err(bad)?;
    match read(&bytes) {
        Some(entries) if !entries.is_empty() => Ok(entries),
        Some(_) => failed(format!("{path} has no key of a kind that is supported")),
        None => failed(format!("{path} is not a keytab")),
    }
}

#[test]
fn keytabs() {
    let entry = |name: &str, kind: u16, size: usize| {
        let short = |text: &[u8]| [&(text.len() as u16).to_be_bytes(), text].concat();
        let parts = name.split('/').collect::<Vec<_>>();
        let mut out = (parts.len() as u16).to_be_bytes().to_vec();
        out.extend(short(b"A.EXAMPLE"));
        parts
            .iter()
            .for_each(|part| out.extend(short(part.as_bytes())));
        out.extend([0, 0, 0, 1, 1, 2, 3, 4, 7]);
        out.extend(kind.to_be_bytes());
        out.extend(short(&vec![9; size]));
        out.extend([0, 0, 1, 7]);
        out
    };
    let sized = |bytes: &[u8]| [&(bytes.len() as u32).to_be_bytes(), bytes].concat();
    let whole = [
        &[5, 2][..],
        &sized(&entry("host/one.example", 18, 32)),
        // A hole, a kind that is not supported, and an entry with room behind it.
        &(-7i32).to_be_bytes(),
        &[0; 7],
        &sized(&entry("host/one.example", 23, 16)),
        &sized(&[entry("HTTP/x/y", 19, 16), vec![0; 9]].concat()),
        &[0; 4],
        b"what comes after the end",
    ]
    .concat();
    let names = |bytes: &[u8]| {
        let entries = read(bytes)?;
        Some(
            entries
                .iter()
                .map(|e| e.owner.to_string())
                .collect::<Vec<_>>(),
        )
    };
    let want = ["host/one.example@A.EXAMPLE", "HTTP/x/y@A.EXAMPLE"];
    assert_eq!(names(&whole).unwrap(), want);
    let ages: Vec<_> = read(&whole).unwrap().iter().map(|e| e.age).collect();
    assert_eq!(ages, [(0x0102_0304, 0x107); 2]);
    for bad in [&b""[..], b"\x05\x01", b"garbage", &whole[..40]] {
        assert_eq!(names(bad), None);
    }
    bu_damage::run("keytabs", 40_000, 1 << 16, &[whole], |bytes| {
        names(bytes);
    });
}
