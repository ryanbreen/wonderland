//! Byte records described by passwd(5), shadow(5), group(5), and gshadow(5).
use super::*;
pub use ac::journal::read;
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    os::unix::fs::MetadataExt,
};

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
    for (above, part) in path.ancestors().enumerate() {
        let m = fs::symlink_metadata(part).map_err(ioerr)?;
        // In a directory such as /tmp, nobody else renames what root owns.
        let shared = m.mode() & 0o022 != 0 && (above == 0 || m.mode() & 0o1000 == 0);
        if !m.is_dir() || (uid == 0 && (m.uid() != 0 || shared)) {
            return Err("unsafe root directory".into());
        }
    }
    Ok(())
}
/// The records of a database, and its other lines. A line whose fields have
/// another number or shape is a record for no program, so it does not stop an
/// edit of the others.
pub(super) fn split(bytes: &[u8], name: &str) -> (Table, Kept) {
    let (mut rows, mut kept) = (Table::new(), Kept::new());
    for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        let row: Row = line
            .split(|b| *b == b':')
            .take(10)
            .map(<[u8]>::to_vec)
            .collect();
        if shaped(&row, name) {
            rows.push(row);
            continue;
        }
        let before = rows.last().map(|row: &Row| row[0].clone());
        kept.push(Other {
            after: before.unwrap_or_default(),
            line: line.to_vec(),
            number: i + 1,
        });
    }
    (rows, kept)
}
/// Whether the fields are a record of the database.
fn shaped(row: &Row, name: &str) -> bool {
    let id = |f: &Vec<u8>| parse::id(f).is_some();
    parse::known_name(&row[0])
        && match (name, row.len()) {
            ("passwd", 7) => id(&row[2]) && id(&row[3]),
            ("shadow", 9) => row[2..].iter().all(|f| f.is_empty() || id(f)),
            ("group", 4) => id(&row[2]),
            ("gshadow", 4) => true,
            _ => false,
        }
}
/// The names that more than one record has.
fn repeated(rows: &Table) -> BTreeSet<&[u8]> {
    let mut seen = HashSet::new();
    let again = rows.iter().filter(|row| !seen.insert(&row[0][..]));
    again.map(|row| &row[0][..]).collect()
}
/// Whether the change of a database makes good records, and says which record it is
/// for. What the change leaves alone can be in any state.
fn check(name: &str, old: &Table, new: &Table) -> Result<()> {
    if old == new {
        return Ok(());
    }
    let kind = || match name.starts_with('g') {
        true => Kind::Twin,
        false => Kind::Other,
    };
    for twice in repeated(old).union(&repeated(new)) {
        let own = |rows: &Table| -> Table {
            rows.iter().filter(|row| row[0] == *twice).cloned().collect()
        };
        if own(old) != own(new) {
            let tool = if name.starts_with('g') { "grpck" } else { "pwck" };
            let user = shown(twice);
            return Err(kind().with(format!(
                "/etc/{name} has more than one entry of '{user}', which {tool} can repair"
            )));
        }
    }
    let known: HashSet<_> = old.iter().collect();
    for row in new.iter().filter(|row| !known.contains(row)) {
        let bad = |f: &Vec<u8>| f.iter().any(|b| *b == b':' || b.is_ascii_control());
        if row.iter().any(bad) || !shaped(row, name) {
            return Err(format!("invalid field in the {name} entry of '{}'", shown(&row[0])).into());
        }
    }
    Ok(())
}
pub(super) fn encode(rows: &Table) -> Vec<u8> {
    let mut data = Vec::new();
    for row in rows {
        data.extend(row.join(&b':'));
        data.push(b'\n');
    }
    data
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
    pub(super) fn bytes(&self, rows: &Table, name: &str) -> Vec<u8> {
        let Some(kept) = self.kept.get(name).filter(|kept| !kept.is_empty()) else {
            return encode(rows);
        };
        let mut behind: BTreeMap<&[u8], Vec<&[u8]>> = BTreeMap::new();
        for other in kept {
            behind.entry(&other.after).or_default().push(&other.line);
        }
        let mut out = Vec::new();
        let mut put = |lines: Vec<&[u8]>| {
            for line in lines {
                out.extend(line);
                out.push(b'\n');
            }
        };
        put(behind.remove(&b""[..]).unwrap_or_default());
        for row in rows {
            put(vec![&row.join(&b':')]);
            put(behind.remove(&row[0][..]).unwrap_or_default());
        }
        for other in kept {
            if behind.contains_key(&other.after[..]) {
                put(vec![&other.line]);
            }
        }
        out
    }
    /// Whether the change from `old` can be written.
    pub fn check(&self, old: &Db) -> Result<()> {
        check("passwd", &old.users, &self.users)?;
        check("shadow", &old.passwords, &self.passwords)?;
        check("group", &old.groups, &self.groups)?;
        match (&old.secrets, &self.secrets) {
            (Some(old), Some(new)) => check("gshadow", old, new),
            (None, Some(new)) => check("gshadow", &Table::new(), new),
            _ => Ok(()),
        }
    }
    pub fn load(root: &Path) -> Result<Self> {
        let mut all = BTreeMap::new();
        let mut table = |name, bytes: &[u8]| {
            let (rows, kept) = split(bytes, name);
            if !kept.is_empty() {
                all.insert(name, kept);
            }
            rows
        };
        let mut required = |name, mode| {
            let bytes = read(root, name, mode)?.ok_or_else(|| format!("missing {name}"))?;
            Ok::<_, Failure>(table(name, &bytes))
        };
        let (passwords, users, groups) = (
            // Diagnose an unconverted tree before rejecting public password fields.
            required("shadow", 0o600)?,
            required("passwd", 0o644)?,
            required("group", 0o644)?,
        );
        let secrets = read(root, "gshadow", 0o600)?
            .map(|bytes| table("gshadow", &bytes));
        Ok(Self {
            users,
            passwords,
            groups,
            secrets,
            kept: all,
            subids: BTreeMap::new(),
        })
    }
    /// A new name must not take up what the groups still give an account that is gone.
    pub fn reserve_login(&self, name: &[u8]) -> Result<()> {
        let lists = |row: &&Row, from: usize| {
            let mut all = row[from..4].iter().flat_map(|list| members(list));
            all.any(|m| m == name)
        };
        let secrets = self.secrets.iter().flatten();
        let group = self.groups.iter().find(|g| lists(g, 3));
        if let Some(group) = group.or_else(|| secrets.into_iter().find(|g| lists(g, 2))) {
            let (group, name) = (shown(&group[0]), shown(name));
            return Err(Kind::Exists.with(format!(
                "group '{group}' still names '{name}', and the account would get its rights; \
                 gpasswd -d '{name}' '{group}' takes the name out"
            )));
        }
        Ok(())
    }
    /// The place of a user's shadow entry. One that is missing is made, with the
    /// field of passwd as its password: no program has another for that account.
    pub fn secret(&mut self, user: &[u8], fresh: impl FnOnce(&[u8]) -> Row) -> Result<usize> {
        let i = user_row(&self.users, user)?;
        if let Some(j) = index(&self.passwords, user) {
            return Ok(j);
        }
        let mut row = fresh(user);
        row[1].clone_from(&self.users[i][1]);
        self.users[i][1] = b"x".to_vec();
        self.passwords.push(row);
        Ok(self.passwords.len() - 1)
    }
    /// The same for a new password, a lock, and the like. A password that is still in
    /// passwd counts for the logins, so it is the one that moves.
    pub fn password(&mut self, user: &[u8], fresh: impl FnOnce(&[u8]) -> Row) -> Result<usize> {
        let j = self.secret(user, fresh)?;
        let i = user_row(&self.users, user)?;
        if self.users[i][1].is_empty() || parse::own_password(&self.users[i][1]) {
            let field = std::mem::replace(&mut self.users[i][1], b"x".to_vec());
            if !field.is_empty() {
                self.passwords[j][1] = field;
            }
        }
        Ok(j)
    }
    /// The password field that counts for a login of the user.
    pub fn hash<'a>(&'a self, user: &'a Row) -> &'a [u8] {
        if parse::own_password(&user[1]) {
            return &user[1];
        }
        index(&self.passwords, &user[0]).map_or(&user[1], |j| &self.passwords[j][1])
    }
    /// The place of a group's entry in gshadow, which is made if it is missing.
    pub fn group_secret(&mut self, group: &[u8]) -> Result<usize> {
        let i = group_row(&self.groups, group)?;
        let rows = commands::protected(self);
        if let Some(j) = index(rows, group) {
            return Ok(j);
        }
        rows.push(vec![group.to_vec(), b"!".to_vec(), vec![], vec![]]);
        let j = rows.len() - 1;
        let list = self.groups[i][3].clone();
        let field = std::mem::replace(&mut self.groups[i][1], b"x".to_vec());
        let row = &mut commands::protected(self)[j];
        (row[1], row[3]) = (field, list);
        Ok(j)
    }
    /// Set the password of a group, which is in gshadow alone.
    pub fn set_group_password(&mut self, group: &[u8], hash: &[u8]) -> Result<()> {
        let j = self.group_secret(group)?;
        let i = group_row(&self.groups, group)?;
        self.groups[i][1] = b"x".to_vec();
        commands::protected(self)[j][1] = hash.to_vec();
        Ok(())
    }
    /// The databases that differ from `old`, in the order of publication.
    pub fn writes(&self, root: &Path, old: &Db) -> Result<Vec<Change>> {
        self.check(old)?;
        let mut writes = Vec::new();
        let mut queue = |name, mode, before: &Table, after: &Table| -> Result<()> {
            if before != after || old.kept.get(name) != self.kept.get(name) {
                let original = read(root, name, mode)?.ok_or("missing original database")?;
                writes.push((name, mode, self.bytes(after, name), original))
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
