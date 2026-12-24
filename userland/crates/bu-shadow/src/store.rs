//! Byte records described by passwd(5), shadow(5), group(5), and gshadow(5).
use super::*;
pub use ac::journal::read;
use std::{
    collections::{BTreeMap, BTreeSet},
    os::unix::fs::MetadataExt,
};

const LIMIT: usize = 1 << 20;
pub type Row = Vec<Vec<u8>>;
pub type Table = Vec<Row>;
/// A database, its mode, its new bytes, and its present bytes.
pub type Change = (&'static str, u32, Vec<u8>, Vec<u8>);
/// A line of a database that is no record. It is written back as it is.
#[derive(Clone, PartialEq, Eq)]
pub struct Other {
    /// The name of the record before it.
    pub after: Vec<u8>,
    pub line: Vec<u8>,
    /// Its number in the file as it was read.
    pub number: usize,
}
impl Other {
    /// What a message can say of it: a line of shadow(5) or gshadow(5) can have
    /// a hash, and messages go to terminals, mail, and logs.
    pub fn shown(&self, name: &str) -> String {
        if name.ends_with("shadow") {
            return format!("on line {}", self.number);
        }
        format!("'{}'", shown(&self.line))
    }
}
pub type Kept = Vec<Other>;
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Db {
    pub users: Table,
    pub passwords: Table,
    pub groups: Table,
    pub secrets: Option<Table>,
    pub kept: BTreeMap<&'static str, Kept>,
    /// For an edit that changes subuid(5) or subgid(5), the file that it read
    /// and the new one.
    pub subids: BTreeMap<&'static str, (Vec<u8>, Vec<u8>)>,
}
pub fn trusted(root: &Path) -> Result<()> {
    let uid = bu_sys::user_ids().1;
    if root.as_os_str().is_empty()
        || root
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("invalid root".into());
    }
    let mut path = if root.is_absolute() {
        PathBuf::from("/")
    } else {
        std::env::current_dir().map_err(ioerr)?
    };
    path.push(root);
    for part in path.ancestors() {
        let m = fs::symlink_metadata(part).map_err(ioerr)?;
        if !m.is_dir() || (uid == 0 && (m.uid() != 0 || m.mode() & 0o022 != 0)) {
            return Err("unsafe root directory".into());
        }
    }
    Ok(())
}
/// The records of a database, and its other lines. A line whose fields have
/// another number or shape is a record for no program, so it does not stop an
/// edit of the others. A record that this version cannot edit safely is an error.
pub(super) fn split(bytes: &[u8], name: &str) -> Result<(Table, Kept)> {
    let (mut rows, mut kept) = (Table::new(), Kept::new());
    let mut names = BTreeSet::new();
    let list = |f: &Vec<u8>| f.is_empty() || f.split(|b| *b == b',').all(parse::known_name);
    let numbers = |f: &[Vec<u8>]| f.iter().all(|f| f.is_empty() || parse::id(f).is_some());
    for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let row: Row = line
            .split(|b| *b == b':')
            .take(10)
            .map(<[u8]>::to_vec)
            .collect();
        let (shaped, valid) = match (name, row.len()) {
            ("passwd", 7) => {
                let ids = [&row[2], &row[3]].iter().all(|f| parse::id(f).is_some());
                (ids, matches!(&row[1][..], b"x" | b"*" | b"!"))
            }
            ("shadow", 9) => (numbers(&row[2..]), true),
            ("group", 4) => {
                let marked = matches!(&row[1][..], b"x" | b"*" | b"!");
                (parse::id(&row[2]).is_some(), marked && list(&row[3]))
            }
            ("gshadow", 4) => (true, list(&row[2]) && list(&row[3])),
            _ => (false, false),
        };
        if !shaped || !parse::known_name(&row[0]) {
            let before = rows.last().map(|row: &Row| row[0].clone());
            kept.push(Other {
                after: before.unwrap_or_default(),
                line: line.to_vec(),
                number: i + 1,
            });
            continue;
        }
        if !valid || line.iter().any(u8::is_ascii_control) || !names.insert(row[0].clone()) {
            return Err(format!(
                "invalid or duplicate {name} entry on line {}",
                i + 1
            )
            .into());
        }
        rows.push(row);
    }
    Ok((rows, kept))
}
/// The records of a database that has nothing else.
pub(super) fn decode(bytes: &[u8], name: &str) -> Result<Table> {
    match split(bytes, name)? {
        (rows, kept) if kept.is_empty() => Ok(rows),
        (_, kept) => Err(format!("invalid {name} entry {}", kept[0].shown(name)).into()),
    }
}
pub(super) fn encode(rows: &Table, name: &str) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    for row in rows {
        if row
            .iter()
            .any(|s| s.contains(&b':') || s.iter().any(u8::is_ascii_control))
        {
            return Err("invalid field".into());
        }
        data.extend(row.join(&b':'));
        data.push(b'\n');
        if data.len() > LIMIT {
            return Err("database exceeds 1 MiB".into());
        }
    }
    decode(&data, name)?;
    Ok(data)
}
pub fn index(rows: &Table, name: &[u8]) -> Option<usize> {
    rows.iter().position(|r| r[0] == name)
}
pub fn lookup(rows: &Table, name: &[u8]) -> Result<usize> {
    index(rows, name).ok_or_else(|| Kind::Missing.with("unknown account or group"))
}
/// The row of user `name`, or the reference's diagnostic when it is absent.
pub fn user_row(rows: &Table, name: &[u8]) -> Result<usize> {
    index(rows, name).ok_or_else(|| absent("user", name))
}
/// The row of group `name`, or the reference's diagnostic when it is absent.
pub fn group_row(rows: &Table, name: &[u8]) -> Result<usize> {
    index(rows, name).ok_or_else(|| absent("group", name))
}
/// `user 'NAME' does not exist`, with malformed bytes escaped, not replaced.
pub fn absent(kind: &str, name: &[u8]) -> Failure {
    Kind::Missing.with(format!("{kind} '{}' does not exist", shown(name)))
}
/// `KIND 'NAME' already exists`.
pub fn present(kind: &str, name: &[u8]) -> Failure {
    Kind::Exists.with(format!("{kind} '{}' already exists", shown(name)))
}
pub fn shown(name: &[u8]) -> impl std::fmt::Display + '_ {
    bu_diag::option_value(OsStr::from_bytes(name))
}
pub fn members(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    value.split(|b| *b == b',').filter(|v| !v.is_empty())
}
impl Db {
    /// A database's new bytes: its records, and the other lines in their places.
    /// Those behind a record that is gone go to the end.
    pub(super) fn bytes(&self, rows: &Table, name: &str) -> Result<Vec<u8>> {
        let data = encode(rows, name)?;
        let Some(kept) = self.kept.get(name).filter(|kept| !kept.is_empty()) else {
            return Ok(data);
        };
        let behind = |name: &[u8]| {
            let own = kept.iter().filter(|other| other.after == name);
            own.flat_map(|other| [&other.line[..], b"\n"])
                .collect::<Vec<_>>()
        };
        let mut out = behind(b"").concat();
        for row in rows {
            out.extend(row.join(&b':'));
            out.push(b'\n');
            out.extend(behind(&row[0]).concat());
        }
        for Other { after, line, .. } in kept {
            if !after.is_empty() && index(rows, after).is_none() {
                out.extend(line);
                out.push(b'\n');
            }
        }
        if out.len() > LIMIT {
            return Err("database exceeds 1 MiB".into());
        }
        Ok(out)
    }
    pub fn preflight(&self) -> Result<()> {
        self.validate_edit()?;
        encode(&self.users, "passwd")?;
        encode(&self.passwords, "shadow")?;
        encode(&self.groups, "group")?;
        if let Some(rows) = &self.secrets {
            encode(rows, "gshadow")?;
        }
        Ok(())
    }
    pub fn load(root: &Path) -> Result<Self> {
        let mut all = BTreeMap::new();
        let mut table = |name, bytes: &[u8]| {
            let (rows, kept) = split(bytes, name)?;
            if !kept.is_empty() {
                all.insert(name, kept);
            }
            Ok::<_, String>(rows)
        };
        let mut required = |name, mode| {
            let bytes = read(root, name, mode)?.ok_or_else(|| format!("missing {name}"))?;
            table(name, &bytes)
        };
        let (passwords, users, groups) = (
            // Diagnose an unconverted tree before rejecting public password fields.
            required("shadow", 0o600)?,
            required("passwd", 0o644)?,
            required("group", 0o644)?,
        );
        let secrets = read(root, "gshadow", 0o600)?
            .map(|bytes| table("gshadow", &bytes))
            .transpose()?;
        Ok(Self {
            users,
            passwords,
            groups,
            secrets,
            kept: all,
            subids: BTreeMap::new(),
        })
    }
    pub fn validate(&self) -> Result<()> {
        self.validate_edit()?;
        let gids: BTreeSet<_> = self.groups.iter().map(|g| g[2].as_slice()).collect();
        if self.users.iter().any(|u| !gids.contains(u[3].as_slice())) {
            return Err("missing primary group".into());
        }
        let users: BTreeSet<_> = self.users.iter().map(|u| u[0].as_slice()).collect();
        if self
            .groups
            .iter()
            .any(|g| members(&g[3]).any(|m| !users.contains(m)))
            || self
                .secrets
                .iter()
                .flatten()
                .any(|g| members(&g[2]).any(|m| !users.contains(m)))
        {
            return Err("unknown group member".into());
        }
        if self.passwords.len() != self.users.len() {
            return Err("unmatched shadow entry".into());
        }
        Ok(())
    }
    pub fn reserve_login(&self, name: &[u8]) -> Result<()> {
        if index(&self.passwords, name).is_some()
            || self
                .groups
                .iter()
                .any(|g| members(&g[3]).any(|m| m == name))
            || self
                .secrets
                .iter()
                .flatten()
                .any(|g| members(&g[2]).any(|m| m == name))
        {
            return Err(Kind::Exists.with("login already in use"));
        }
        Ok(())
    }
    pub fn validate_edit(&self) -> Result<()> {
        let names = |rows: &Table| rows.iter().map(|r| r[0].clone()).collect::<BTreeSet<_>>();
        let users = names(&self.users);
        if !users.is_subset(&names(&self.passwords)) {
            return Err("inconsistent password records".into());
        }
        if let Some(s) = &self.secrets {
            if names(s) != names(&self.groups) {
                return Err("inconsistent group names".into());
            }
            for g in s {
                if g[3] != self.groups[lookup(&self.groups, &g[0])?][3] {
                    return Err("inconsistent protected group".into());
                }
            }
        }
        Ok(())
    }
    /// The databases that differ from `old`, in the order of publication.
    pub fn writes(&self, root: &Path, old: &Db) -> Result<Vec<Change>> {
        self.validate_edit()?;
        let mut writes = Vec::new();
        let mut queue = |name, mode, before: &Table, after: &Table| -> Result<()> {
            if before != after || old.kept.get(name) != self.kept.get(name) {
                let original = read(root, name, mode)?.ok_or("missing original database")?;
                writes.push((name, mode, self.bytes(after, name)?, original))
            }
            Ok(())
        };
        queue("shadow", 0o600, &old.passwords, &self.passwords)?;
        if let (Some(a), Some(b)) = (&old.secrets, &self.secrets) {
            queue("gshadow", 0o600, a, b)?
        }
        queue("group", 0o644, &old.groups, &self.groups)?;
        queue("passwd", 0o644, &old.users, &self.users)?;
        for (name, (before, new)) in &self.subids {
            // The caller may have read it without the lock.
            if read(root, name, 0o644)?.as_ref() != Some(before) {
                return Err("account database changed".into());
            }
            if before != new {
                writes.push((name, 0o644, new.clone(), before.clone()))
            }
        }
        Ok(writes)
    }
}
