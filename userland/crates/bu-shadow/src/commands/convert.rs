//! pwconv(8), pwunconv(8), grpconv(8), and grpunconv(8) accept public password
//! fields and incomplete pairs. The normal editor deliberately refuses both. They
//! work on the lines as they are, so a line that is no entry stays where it is.
use super::*;
use check::Lines;
use std::collections::{HashMap, HashSet};

struct Pair {
    normal: &'static str,
    private: &'static str,
    normal_row: fn(&[u8]) -> Option<Row>,
    private_row: fn(&[u8]) -> Option<Row>,
    /// The commands that repair the pair.
    checker: &'static str,
    editor: &'static str,
}
const USERS: Pair = Pair {
    normal: "passwd",
    private: "shadow",
    normal_row: check::passwd_row,
    private_row: check::shadow_row,
    checker: "pwck",
    editor: "vipw",
};
const GROUPS: Pair = Pair {
    normal: "group",
    private: "gshadow",
    normal_row: check::group_row,
    private_row: check::gshadow_row,
    checker: "grpck",
    editor: "vigr",
};

fn open(root: &Path, name: &str) -> Result<Option<Lines>> {
    let given = Path::new("/etc").join(name);
    match Lines::read(Some(root), &given) {
        Ok(lines) => Ok(Some(lines)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot open {}: {}", given.display(), ioerr(e)).into()),
    }
}

/// The entries of a file and the index of each line. A name of two lines is an
/// error, because each of them could be the user that a password is for.
fn entries(file: &Lines, pair: &Pair) -> Result<Vec<(usize, Row)>> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (at, line) in file.lines.iter().enumerate() {
        let line = line.as_deref().unwrap_or_default();
        let Some(row) = (pair.normal_row)(line).filter(|_| !check::is_nis(line)) else {
            continue;
        };
        if !seen.insert(row[0].clone()) {
            return Err(Kind::Status(3).with(format!(
                "/etc/{} has more than one line of '{}', which {} can repair",
                pair.normal,
                shown(&row[0]),
                pair.checker
            )));
        }
        rows.push((at, row));
    }
    Ok(rows)
}

/// Move each password to the protected file, and make that file agree.
fn protect(root: &Path, tool: &str, pair: &Pair, mut public: Lines, hidden: Option<Lines>) -> Result<()> {
    let users = pair.normal == "passwd";
    let rows = entries(&public, pair)?;
    let names: HashSet<_> = rows.iter().map(|(_, row)| &row[0]).collect();
    let made = hidden.is_none();
    let mut hidden = hidden.unwrap_or_else(|| Lines::empty(root, pair.private));
    // The first line of a name counts, as for a login.
    let mut places: HashMap<Vec<u8>, usize> = HashMap::new();
    for at in 0..hidden.lines.len() {
        let line = hidden.lines[at].as_deref().unwrap_or_default();
        let Some(row) = (pair.private_row)(line).filter(|_| !check::is_nis(line)) else {
            continue;
        };
        if names.contains(&row[0]) {
            places.entry(row[0].clone()).or_insert(at);
        } else {
            hidden.delete(at);
        }
    }
    let defaults = match users {
        true => edit::Defaults::load(root)?,
        false => edit::Defaults::default(),
    };
    // Only root and the owner of an offline tree get here, so SOURCE_DATE_EPOCH
    // cannot move the aging of anybody else's password.
    let day = source_day().to_string().into_bytes();
    let mut added = Vec::new();
    for (at, mut row) in rows {
        let old = places.get(&row[0]).copied();
        let mut entry = match old.and_then(|at| (pair.private_row)(hidden.lines[at].as_deref()?)) {
            Some(entry) => entry,
            None if users => aging(&defaults, &row[0], &row[1]),
            None => vec![row[0].clone(), row[1].clone(), vec![], vec![]],
        };
        // Nobody's password is behind an empty field, and what the protected file has, a
        // password or a lock, is what our programs heed. Without it the account would open
        // to everybody.
        let keeps = row[1].is_empty() && !entry[1].is_empty();
        if keeps && old.is_some() {
            let name = shown(&row[0]);
            let what = if entry[1].iter().all(|b| b"!*".contains(b)) { "lock" } else { "password" };
            bu_sys::eprintln!(
                "{tool}: '{name}' has an empty field in /etc/{} and keeps its {what} in /etc/{}",
                pair.normal,
                pair.private
            );
        } else if row[1] != b"x" {
            entry[1] = row[1].clone();
        }
        if users && (row[1] != b"x" && !keeps || old.is_none()) {
            entry[2] = day.clone();
        }
        if !users {
            entry[3] = row[3].clone();
        }
        match old {
            Some(at) if hidden.lines[at] != Some(entry.join(&b':')) => hidden.set(at, &entry),
            Some(_) => {}
            None => added.push(entry),
        }
        if row[1] != b"x" {
            row[1] = b"x".to_vec();
            public.set(at, &row);
        }
    }
    for entry in &added {
        hidden.add(entry);
    }
    let mut files = [public, hidden];
    if made {
        let [_, hidden] = &mut files;
        let bytes = hidden.bytes();
        ac::replace(root, pair.private, &bytes, 0o600, &mut || Ok(()))?;
        hidden.changed = false;
        hidden.was = bytes;
    }
    // The receiving copy is durable before any original value goes. When the second
    // write fails, or never comes, the logins take the passwords that are still in
    // passwd, and the conversion can be repeated.
    check::write(&files, users)
}

/// Give each password back, and remove the protected file. No copy of that stays, so
/// a damaged or repeated line of an account whose password is there stops this. So
/// does an empty public field: the logins take the protected one, and without it the
/// account would open to everybody.
fn expose(pair: &Pair, mut public: Lines, hidden: &Lines) -> Result<()> {
    let name = |line: &[u8]| line.split(|b| *b == b':').next().unwrap_or_default().to_vec();
    let mut theirs: HashMap<Vec<u8>, Vec<&[u8]>> = HashMap::new();
    for line in hidden.lines.iter().flatten() {
        theirs.entry(name(line)).or_default().push(line);
    }
    entries(&public, pair)?;
    let password = |line: &[u8]| line.split(|b| *b == b':').nth(1).map(<[u8]>::to_vec);
    // An empty field and a lock are the same for a group, where nobody but a member
    // comes in without a password.
    let lock = |b: &u8| pair.normal == "group" && matches!(b, b'!' | b'*' | b'x');
    for at in 0..public.lines.len() {
        let line = public.lines[at].clone().unwrap_or_default();
        let Some(lines) = theirs.get(&name(&line)).filter(|_| !check::is_nis(&line)) else {
            continue;
        };
        let field = password(&line);
        if field.as_deref() == Some(b"")
            && lines.iter().filter_map(|line| password(line)).any(|field| !field.iter().all(lock))
        {
            return Err(Kind::Status(3).with(format!(
                "'{}' has an empty field in /etc/{} and a password in /etc/{}, which would be \
                 lost; {} can put an x in the empty field",
                shown(&name(&line)),
                pair.normal,
                pair.private,
                pair.editor
            )));
        }
        // Any other field than x is the password already.
        if field.as_deref() != Some(b"x") {
            continue;
        }
        let secret = match lines[..] {
            [one] => (pair.private_row)(one),
            _ => None,
        };
        let row = (pair.normal_row)(&line);
        let file = if row.is_none() { pair.normal } else { pair.private };
        let (Some(mut row), Some(secret)) = (row, secret) else {
            return Err(Kind::Status(3).with(format!(
                "/etc/{file} has a damaged line of '{}', or more than one, and the password would \
                 be lost; {} or {} can repair that",
                shown(&name(&line)),
                pair.checker,
                pair.editor
            )));
        };
        row[1] = secret[1].clone();
        public.set(at, &row);
    }
    check::write(&[public], false)?;
    fs::remove_file(&hidden.path).map_err(ioerr)?;
    fs::File::open(hidden.path.parent().unwrap_or(Path::new("/")))
        .and_then(|dir| ac::flush(&dir))
        .map_err(|e| ioerr(e).into())
}

pub(super) fn run(root: &Path, tool: &str, live: bool) -> Result<()> {
    let pair = if tool.starts_with("grp") { GROUPS } else { USERS };
    let undo = tool.contains("unconv");
    if live && undo && cfg!(target_os = "breenix") {
        return Err("the programs of Breenix need a shadowed system, use -R with another tree".into());
    }
    check::locked(Some(root), &[], || {
        let public = open(root, pair.normal)?;
        let public = public.ok_or(format!("missing /etc/{}", pair.normal))?;
        match open(root, pair.private)? {
            None if undo => Ok(()),
            Some(hidden) if undo => expose(&pair, public, &hidden),
            hidden => protect(root, tool, &pair, public, hidden),
        }
    })
}
