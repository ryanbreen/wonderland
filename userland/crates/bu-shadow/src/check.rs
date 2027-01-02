//! pwck(8) and grpck(8): look at each line of a pair of account files, ask about
//! what can be repaired, and write the files once at the end.
//!
//! These two work on the lines as they are, because a damaged file is what they
//! are for. They ask their questions without a lock and with the signals as usual,
//! so nobody waits for an answer. Then they take the locks, and write only when the
//! files are still those that the questions were about.
use super::*;
use others::Others;
use std::{
    collections::{HashMap, HashSet},
    fmt::Display,
    io::{self, BufRead, Write},
    os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
};

type Line = Vec<u8>;
type Count = HashMap<Vec<u8>, usize>;

/// One of the two files.
pub struct Lines {
    pub path: PathBuf,
    /// The path without the directory of -R.
    given: PathBuf,
    /// The bytes that the questions are about.
    pub was: Vec<u8>,
    pub lines: Vec<Option<Line>>,
    pub changed: bool,
}
impl Lines {
    /// A file of the etc directory of `root` that does not exist yet.
    pub fn empty(root: &Path, name: &str) -> Self {
        let given = Path::new("/etc").join(name);
        Self {
            path: under(Some(root), given.as_os_str().as_bytes()),
            given,
            was: Vec::new(),
            lines: Vec::new(),
            changed: false,
        }
    }
    pub fn read(root: Option<&Path>, given: &Path) -> io::Result<Self> {
        let path = under(root, given.as_os_str().as_bytes());
        if !fs::metadata(&path)?.is_file() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let was = fs::read(&path)?;
        let lines = was
            .split_inclusive(|b| *b == b'\n')
            .map(|line| Some(line.strip_suffix(b"\n").unwrap_or(line).to_vec()))
            .collect();
        Ok(Self {
            path,
            given: given.to_owned(),
            was,
            lines,
            changed: false,
        })
    }
    pub fn delete(&mut self, at: usize) {
        self.lines[at] = None;
        self.changed = true;
    }
    pub fn set(&mut self, at: usize, fields: &[Vec<u8>]) {
        self.lines[at] = Some(fields.join(&b':'));
        self.changed = true;
    }
    /// Add a line before the entries of NIS, or at the end.
    pub fn add(&mut self, fields: &[Vec<u8>]) {
        let nis = |line: &Option<Line>| line.as_deref().is_some_and(is_nis);
        let at = self.lines.iter().position(nis).unwrap_or(self.lines.len());
        self.lines.insert(at, None);
        self.set(at, fields);
    }
    pub fn bytes(&self) -> Vec<u8> {
        let lines = self.lines.iter().flatten();
        lines.flat_map(|line| [&line[..], b"\n"].concat()).collect()
    }
    /// How many of the lines that `valid` accepts have each name.
    fn names(&self, valid: impl Fn(&[u8]) -> Option<Row>) -> Count {
        let mut count = Count::new();
        for row in self.lines.iter().flatten().filter_map(|line| valid(line)) {
            *count.entry(row[0].clone()).or_default() += 1;
        }
        count
    }
    fn shown(&self) -> impl Display + '_ {
        shown(self.given.as_os_str().as_bytes())
    }
}

fn under(root: Option<&Path>, path: &[u8]) -> PathBuf {
    match root {
        Some(root) => root.join(super::path(edit::relative(path))),
        None => super::path(path).to_owned(),
    }
}

/// An entry of NIS, such as `+` or `-name`, which is for getpwent(3) alone.
pub fn is_nis(line: &[u8]) -> bool {
    matches!(line.first(), Some(b'+' | b'-'))
}
fn split(line: &[u8], count: usize) -> Option<Row> {
    let row: Row = line.split(|b| *b == b':').map(<[u8]>::to_vec).collect();
    (row.len() == count).then_some(row)
}
/// A user or group ID, or a day, in the spellings that strtoul(3) reads.
fn value(field: &[u8]) -> Option<u32> {
    let digits = field.trim_ascii_start();
    let digits = digits.strip_prefix(b"+").unwrap_or(digits);
    let all = !digits.is_empty() && digits.iter().all(u8::is_ascii_digit);
    std::str::from_utf8(digits).ok().filter(|_| all)?.parse().ok()
}
pub fn passwd_row(line: &[u8]) -> Option<Row> {
    split(line, 7).filter(|row| value(&row[2]).is_some() && value(&row[3]).is_some())
}
pub fn shadow_row(line: &[u8]) -> Option<Row> {
    split(line, 9).filter(|row| row[2..].iter().all(|f| f.is_empty() || value(f).is_some()))
}
pub fn group_row(line: &[u8]) -> Option<Row> {
    split(line, 4).filter(|row| value(&row[2]).is_some())
}
/// A line with fewer fields has the others empty.
pub fn gshadow_row(line: &[u8]) -> Option<Row> {
    let mut row: Row = line.split(|b| *b == b':').map(<[u8]>::to_vec).collect();
    if row.len() > 4 || is_nis(line) {
        return None;
    }
    row.resize(4, Vec::new());
    Some(row)
}

/// What a question says of a line. A line of shadow(5) or gshadow(5) can have a
/// hash, and questions go to terminals and logs, so a long field is left out.
fn quoted(line: &[u8], secret: bool) -> String {
    let field = |(i, field): (usize, &[u8])| {
        let long = field.len() > 12 && !field.contains(&b',');
        match secret && long && (i > 0 || field.contains(&b'$')) {
            true => String::from("(hidden)"),
            false => shown(field).to_string(),
        }
    };
    let fields = line.split(|b| *b == b':').enumerate().map(field);
    fields.collect::<Vec<_>>().join(":")
}

struct Session {
    read_only: bool,
    /// Something is wrong, whether or not a question was asked about it.
    wrong: bool,
}
impl Session {
    fn say(&self, line: impl Display) -> Result<()> {
        writeln!(bu_sys::stdout(), "{line}").map_err(|e| ioerr(e).into())
    }
    fn fault(&mut self, line: impl Display) -> Result<()> {
        self.wrong = true;
        self.say(line)
    }
    /// One line of the input that starts with y or Y is a yes, and so nothing
    /// that ends the input is one.
    fn agreed(&mut self, what: &str, question: impl Display) -> Result<bool> {
        if !what.is_empty() {
            self.fault(what)?;
        }
        self.wrong = true;
        let mut out = bu_sys::stdout();
        write!(out, "{question}? ").map_err(ioerr)?;
        if self.read_only {
            self.say("No")?;
            return Ok(false);
        }
        out.flush().map_err(ioerr)?;
        let mut answer = Vec::new();
        let mut input = io::stdin().lock();
        input.read_until(b'\n', &mut answer).map_err(ioerr)?;
        Ok(matches!(answer.first(), Some(b'y' | b'Y')))
    }
    /// Ask about the line `at`, and delete it after a yes.
    fn deleted(&mut self, file: &mut Lines, at: usize, what: &str, secret: bool) -> Result<bool> {
        let line = quoted(file.lines[at].as_deref().unwrap_or_default(), secret);
        let yes = self.agreed(what, format!("delete line '{line}'"))?;
        if yes {
            file.delete(at);
        }
        Ok(yes)
    }
}

/// Whether a name has more than one line, and one fewer line of it.
fn repeated(names: &Count, name: &[u8]) -> bool {
    names.get(name).is_some_and(|n| *n > 1)
}
fn drop_one(names: &mut Count, name: &[u8]) {
    if let Some(n) = names.get_mut(name) {
        *n -= 1;
    }
}
fn has(names: &Count, name: &[u8]) -> bool {
    names.get(name).is_some_and(|n| *n > 0)
}
/// One field of each line of a file of the same root that this only reads.
fn column(root: Option<&Path>, file: &str, field: usize) -> Result<HashSet<Vec<u8>>> {
    let text = match fs::read(under(root, file.as_bytes())) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        text => text.map_err(|_| Kind::Status(3).with(format!("cannot open {file}")))?,
    };
    let lines = text.split(|b| *b == b'\n').filter(|line| !is_nis(line));
    let fields = lines.filter_map(|line| line.split(|b| *b == b':').nth(field));
    Ok(fields.map(<[u8]>::to_vec).collect())
}

fn passwd(s: &mut Session, args: &Args, root: Option<&Path>, files: &mut [Lines]) -> Result<()> {
    let quiet = args.has("quiet");
    let (main, rest) = files.split_first_mut().ok_or("no file")?;
    let groups = column(root, "/etc/group", 2)?;
    let groups: HashSet<_> = groups.iter().filter_map(|gid| value(gid)).collect();
    let others = Others::of(root.unwrap_or(Path::new("/")));
    // login.defs(5) says which home is for an account without one, and which IDs are
    // for services, whose homes come with them.
    let defaults = edit::Defaults::load(root.unwrap_or(Path::new("/")));
    let known = defaults.as_ref().ok();
    let homeless = known.map_or(&b""[..], |known| known.value("NONEXISTENT", b""));
    let system = known.and_then(|known| known.range("UID", true).ok()).unwrap_or(101..=999);
    let user = |line: &[u8]| passwd_row(line).filter(|_| !is_nis(line));
    let secret = |line: &[u8]| shadow_row(line).filter(|_| !is_nis(line));
    let mut names = main.names(user);
    let mut secrets = rest.first().map(|shadow| shadow.names(secret)).unwrap_or_default();
    for at in 0..main.lines.len() {
        let line = main.lines[at].clone().unwrap_or_default();
        if is_nis(&line) {
            continue;
        }
        let Some(mut row) = user(&line) else {
            s.deleted(main, at, "invalid password file entry", false)?;
            continue;
        };
        if repeated(&names, &row[0]) && s.deleted(main, at, "duplicate password entry", false)? {
            drop_one(&mut names, &row[0]);
            continue;
        }
        let name = shown(&row[0]).to_string();
        if !args.has("badname") && !parse::valid_name(&row[0]) {
            s.fault(format!("invalid user name '{name}': use --badname to ignore"))?;
        }
        if value(&row[2]) == Some(u32::MAX) {
            s.fault(format!("invalid user ID '{}'", shown(&row[2])))?;
        }
        if !quiet {
            let gid = value(&row[3]);
            if !gid.is_some_and(|gid| groups.contains(&gid)) {
                let text = format!("user '{name}': no group {}", shown(&row[3]));
                match gid.map_or(Ok(false), |gid| others.find("GID", gid)) {
                    Ok(true) => {}
                    Ok(false) => s.fault(text)?,
                    Err(why) => s.fault(format!("{text}: {}", why.lossy()))?,
                }
            }
            let system = value(&row[2]).is_some_and(|uid| system.contains(&uid));
            for (what, file) in [("directory", &row[5]), ("program", &row[6])] {
                let homeless = what == "directory" && (system || file == homeless);
                let wrong = match fs::metadata(under(root, file)) {
                    _ if file.is_empty() => continue,
                    Err(_) if homeless => continue,
                    Err(_) => "does not exist",
                    Ok(found) if what == "program" && found.is_dir() => "is a directory",
                    Ok(found) if what == "directory" && !found.is_dir() => "is not a directory",
                    Ok(_) => continue,
                };
                s.fault(format!("user '{name}': {what} '{}' {wrong}", shown(file)))?;
            }
        }
        let Some(shadow) = rest.first_mut() else {
            continue;
        };
        if !has(&secrets, &row[0]) {
            let what = format!("no matching password file entry in {}", shadow.shown());
            if s.agreed(&what, format!("add user '{name}' in {}", shadow.shown()))? {
                let defaults = match &defaults {
                    Ok(defaults) => defaults,
                    // The other repairs do not depend on the settings.
                    Err(why) => {
                        bu_sys::eprintln!("pwck: user '{name}' is not added: {why}");
                        continue;
                    }
                };
                let mut entry = commands::aging(defaults, &row[0], &row[1]);
                entry[2] = source_day().to_string().into_bytes();
                shadow.add(&entry);
                *secrets.entry(row[0].clone()).or_default() += 1;
                if row[1] != b"x" {
                    row[1] = b"x".to_vec();
                    main.set(at, &row);
                }
            }
        } else if !quiet && row[1] != b"x" {
            s.fault(format!(
                "user {name} has an entry in {}, but its password field in {} is not set to 'x'",
                shadow.shown(),
                main.shown()
            ))?;
        }
    }
    let Some(shadow) = rest.first_mut() else {
        return Ok(());
    };
    let absent = format!("no matching password file entry in {}", main.shown());
    for at in 0..shadow.lines.len() {
        let line = shadow.lines[at].clone().unwrap_or_default();
        if is_nis(&line) {
            continue;
        }
        let Some(row) = secret(&line) else {
            s.deleted(shadow, at, "invalid shadow password file entry", true)?;
            continue;
        };
        if repeated(&secrets, &row[0])
            && s.deleted(shadow, at, "duplicate shadow password entry", true)?
        {
            drop_one(&mut secrets, &row[0]);
            continue;
        }
        if !has(&names, &row[0]) {
            if s.deleted(shadow, at, &absent, true)? {
                drop_one(&mut secrets, &row[0]);
            }
            continue;
        }
        if !quiet && value(&row[2]).is_some_and(|day| day > ac::today()) {
            let name = shown(&row[0]);
            s.fault(format!("user {name}: last password change in the future"))?;
        }
    }
    Ok(())
}

/// Ask about each member of a list who is no user, and give the list without
/// those to delete. One that a source of accounts may have stays.
fn without_strangers(
    s: &mut Session,
    (users, others): (&HashSet<Vec<u8>>, Others),
    group: &str,
    kind: &str,
    list: &[u8],
) -> Result<Option<Vec<u8>>> {
    let (mut kept, mut changed) = (Vec::new(), false);
    for member in members(list) {
        let name = shown(member);
        let is_known = users.contains(member) || match others.find_uid(member) {
            Ok(found) => found.is_some(),
            Err(why) => {
                s.fault(format!("{group}: no {kind}user {name}: {}", why.lossy()))?;
                true
            }
        };
        if !is_known
            && s.agreed(
                &format!("{group}: no {kind}user {name}"),
                format!("delete {kind}member '{name}'"),
            )?
        {
            changed = true;
        } else {
            kept.push(member);
        }
    }
    Ok(changed.then(|| kept.join(&b',')))
}

/// Tell of the members that only the first of two files gives a group. That alone
/// is not wrong.
fn only(
    s: &Session,
    group: &str,
    (list, file): (&[u8], impl Display),
    (other, without): (&[u8], impl Display),
) -> Result<()> {
    let other: HashSet<_> = members(other).collect();
    for member in members(list).filter(|member| !other.contains(member)) {
        let member = shown(member);
        s.say(format!(
            "'{member}' is a member of the '{group}' group in {file} but not in {without}"
        ))?;
    }
    Ok(())
}

fn group(s: &mut Session, args: &Args, root: Option<&Path>, files: &mut [Lines]) -> Result<()> {
    let (main, rest) = files.split_first_mut().ok_or("no file")?;
    let users = column(root, "/etc/passwd", 0)?;
    let users = (&users, Others::of(root.unwrap_or(Path::new("/"))));
    let user = |line: &[u8]| group_row(line).filter(|_| !is_nis(line));
    let mut names = main.names(user);
    let mut secrets = rest.first().map(|file| file.names(gshadow_row)).unwrap_or_default();
    // The members that the first line of each group has.
    let mut listed: HashMap<Vec<u8>, Vec<u8>> = HashMap::new();
    let mut theirs = listed.clone();
    for row in rest.iter().flat_map(|file| file.lines.iter().flatten()) {
        if let Some(mut row) = gshadow_row(row) {
            let list = row.swap_remove(3);
            theirs.entry(row.swap_remove(0)).or_insert(list);
        }
    }
    let warn = !args.has("silence-warnings");
    for at in 0..main.lines.len() {
        let line = main.lines[at].clone().unwrap_or_default();
        if is_nis(&line) {
            continue;
        }
        let Some(mut row) = user(&line) else {
            s.deleted(main, at, "invalid group file entry", false)?;
            continue;
        };
        if repeated(&names, &row[0]) && s.deleted(main, at, "duplicate group entry", false)? {
            drop_one(&mut names, &row[0]);
            continue;
        }
        let name = shown(&row[0]).to_string();
        if new_group(&row[0]).is_err() {
            s.fault(format!("invalid group name '{name}'"))?;
        }
        if value(&row[2]) == Some(u32::MAX) {
            s.fault(format!("invalid group ID '{}'", shown(&row[2])))?;
        }
        if let Some(list) = without_strangers(s, users, &format!("group {name}"), "", &row[3])? {
            row[3] = list;
            main.set(at, &row);
        }
        let Some(gshadow) = rest.first_mut() else {
            continue;
        };
        if !has(&secrets, &row[0]) {
            let what = format!("no matching group file entry in {}", gshadow.shown());
            if s.agreed(&what, format!("add group '{name}' in {}", gshadow.shown()))? {
                let entry = [&row[0][..], &row[1], b"", &row[3]].map(<[u8]>::to_vec);
                gshadow.add(&entry);
                *secrets.entry(row[0].clone()).or_default() += 1;
                if row[1] != b"x" {
                    row[1] = b"x".to_vec();
                    main.set(at, &row);
                }
            }
        } else {
            if warn {
                let theirs = theirs.get(&row[0]).map(Vec::as_slice).unwrap_or_default();
                only(s, &name, (&row[3], main.shown()), (theirs, gshadow.shown()))?;
            }
            if row[1] != b"x" {
                s.fault(format!(
                    "group {name} has an entry in {}, but its password field in {} is not set to 'x'",
                    gshadow.shown(),
                    main.shown()
                ))?;
            }
        }
        listed.entry(row[0].clone()).or_insert_with(|| row[3].clone());
    }
    let Some(gshadow) = rest.first_mut() else {
        return Ok(());
    };
    let absent = format!("no matching group file entry in {}", main.shown());
    for at in 0..gshadow.lines.len() {
        let line = gshadow.lines[at].clone().unwrap_or_default();
        let Some(mut row) = gshadow_row(&line) else {
            s.deleted(gshadow, at, "invalid shadow group file entry", true)?;
            continue;
        };
        if repeated(&secrets, &row[0])
            && s.deleted(gshadow, at, "duplicate shadow group entry", true)?
        {
            drop_one(&mut secrets, &row[0]);
            continue;
        }
        if !has(&names, &row[0]) {
            if s.deleted(gshadow, at, &absent, true)? {
                drop_one(&mut secrets, &row[0]);
            }
            continue;
        }
        let name = shown(&row[0]).to_string();
        if warn {
            let theirs = listed.get(&row[0]).map(Vec::as_slice).unwrap_or_default();
            only(s, &name, (&row[3], gshadow.shown()), (theirs, main.shown()))?;
        }
        let label = format!("shadow group {name}");
        for (field, kind) in [(2, "administrative "), (3, "")] {
            if let Some(list) = without_strangers(s, users, &label, kind, &row[field])? {
                row[field] = list;
                gshadow.set(at, &row);
            }
        }
    }
    Ok(())
}

/// Order the first file by ID, and give the second one the order of the first. The
/// lines that are no entries follow those that are. In each file, an entry of NIS
/// and what is behind it stay, because the place of such an entry has a meaning.
fn sort(files: &mut [Lines], valid: fn(&[u8]) -> Option<Row>, hidden: fn(&[u8]) -> Option<Row>) {
    let Some((main, rest)) = files.split_first_mut() else {
        return;
    };
    let order = |file: &mut Lines, key: &dyn Fn(&[u8]) -> usize| {
        let before = file.lines.clone();
        let nis = |line: &Option<Line>| line.as_deref().is_some_and(is_nis);
        let count = file.lines.iter().position(nis).unwrap_or(file.lines.len());
        file.lines[..count].sort_by_key(|line| line.as_deref().map(key));
        file.changed |= before != file.lines;
    };
    let id = |line: &[u8]| valid(line).and_then(|row| value(&row[2]));
    order(main, &|line| id(line).map_or(usize::MAX, |id| id as usize));
    let mut places = HashMap::new();
    for (place, line) in main.lines.iter().flatten().enumerate() {
        if let Some(row) = valid(line) {
            places.entry(row[0].clone()).or_insert(place);
        }
    }
    let place = |line: &[u8]| hidden(line).and_then(|row| places.get(&row[0]).copied());
    for file in rest {
        order(file, &|line| place(line).unwrap_or(usize::MAX));
    }
}

/// The lock of a file that is not of an etc directory: a file of its own with the
/// number of this process.
struct Held(PathBuf);
impl Held {
    fn take(file: &Lines) -> Result<Self> {
        let lock = beside(&file.path, ".lock");
        let mut made = match create(&lock, 0o600) {
            Ok(made) => made,
            Err(e) => {
                let why = match e.kind() {
                    io::ErrorKind::AlreadyExists => {
                        format!("existing lock file {}", lock.display())
                    }
                    _ => bu_diag::file_error(&e),
                };
                let then = format!("cannot lock {}; try again later.", file.shown());
                return Err(Kind::Status(4).with(why).and(then));
            }
        };
        let held = Self(lock);
        let written = writeln!(made, "{}", std::process::id());
        written.map_err(|e| Failure::from(ioerr(e)))?;
        Ok(held)
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn beside(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}
fn create(path: &Path, mode: u32) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true).mode(mode).open(path)
}

/// Write a file beside `path` with its owner and this mode, and rename it to `name`.
fn publish(path: &Path, name: &Path, bytes: &[u8], own: (&fs::Metadata, u32)) -> io::Result<()> {
    let (own, mode) = own;
    let staged = beside(path, "+");
    let mut file = create(&staged, 0o600)?;
    let written = (|| {
        file.write_all(bytes)?;
        let now = file.metadata()?;
        if (now.uid(), now.gid()) != (own.uid(), own.gid()) {
            fchown(&file, Some(own.uid()), Some(own.gid()))?;
        }
        file.set_permissions(fs::Permissions::from_mode(mode))?;
        ac::flush(&file)?;
        fs::rename(&staged, name)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&staged);
    }
    written?;
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    ac::flush(&fs::File::open(parent.unwrap_or(Path::new(".")))?)
}

fn failed(file: &Lines, why: String) -> Failure {
    Kind::Status(5).with(format!("cannot update {}: {why}", file.shown()))
}

/// Under the locks, write each changed file, with a copy of the old one beside it.
/// The second file goes first: a password that moves there is in both before it is
/// in one, so a crash loses nothing. The copy of the first file is for root alone
/// when it has a password, or when `private` says that it is where passwords were.
pub fn write(files: &[Lines], private: bool) -> Result<()> {
    for file in files {
        if fs::read(&file.path).map_err(|e| failed(file, bu_diag::file_error(&e)))? != file.was {
            return Err(failed(file, "it changed in the meantime".into()));
        }
    }
    for (at, file) in files.iter().enumerate().rev().filter(|(_, file)| file.changed) {
        let own = fs::symlink_metadata(&file.path).map_err(|e| failed(file, bu_diag::file_error(&e)))?;
        if !own.is_file() || own.nlink() != 1 {
            return Err(failed(file, "it is not a file with one name".into()));
        }
        let mode = own.mode() & 0o7777;
        let kept = match at {
            0 if private || ac::has_password(&file.was) => 0o600,
            0 => 0o777,
            _ => 0o640,
        };
        let bytes = file.bytes();
        publish(&file.path, &beside(&file.path, "-"), &file.was, (&own, mode & kept))
            .and_then(|()| publish(&file.path, &file.path, &bytes, (&own, mode)))
            .map_err(|e| failed(file, bu_diag::file_error(&e)))?;
    }
    Ok(())
}

/// Do `operation` under the locks of the files, and with the signals held off.
pub fn locked(
    etc: Option<&Path>,
    files: &[Lines],
    operation: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let previous = deferred()?;
    let result = match etc {
        Some(root) => cleanup::journaled(root, || {
            trusted(root)?;
            let _lock = ac::Lock::acquire_prefix(root)?;
            commands::locked(root, |_| operation())
        }),
        None => files
            .iter()
            .map(Held::take)
            .collect::<Result<Vec<_>>>()
            .and_then(|_held| operation()),
    };
    previous.restore().map_err(ioerr)?;
    result
}

/// The root of the pair, when it is that of an etc directory, which has locks that
/// every program shares.
fn etc_of(paths: &[PathBuf], standard: [&str; 2]) -> Option<PathBuf> {
    let mut roots = paths.iter().zip(standard).map(|(path, name)| {
        let root = path.parent()?.parent()?;
        (root.join(name) == *path).then(|| match root.as_os_str().is_empty() {
            true => PathBuf::from("."),
            false => root.to_owned(),
        })
    });
    let first = roots.next()??;
    roots.all(|root| root.as_ref() == Some(&first)).then_some(first)
}

pub fn run(tool: &str, args: &Args) -> Result<()> {
    let standard = match tool {
        "pwck" => ["etc/passwd", "etc/shadow"],
        _ => ["etc/group", "etc/gshadow"],
    };
    if args.has("badname") {
        bu_sys::eprintln!("{tool}: WARNING: --badname is deprecated and will be removed");
    }
    if args.has("sort") && args.has("read-only") {
        return Err(Kind::Combination.with("-s and -r are incompatible"));
    }
    if args.0.operands.len() > 2 {
        return Err(Kind::Combination.with("expected at most two files"));
    }
    let root = args.has("root").then(|| root_path(args)).transpose()?;
    let root = root.as_deref();
    if let Some(root) = root {
        is_live(root)?;
    }
    let (real, effective) = bu_sys::user_ids();
    if real != effective {
        return Err(denied(tool));
    }
    let usual = args.0.operands.is_empty();
    if usual && is_live(root.unwrap_or(Path::new("/")))? {
        commands::has_account_files()?;
    }
    if usual && tool == "pwck" && ac::master::used(root.unwrap_or(Path::new("/"))) {
        return Err("the accounts are in /etc/master.passwd, which pwd_mkdb -C checks".into());
    }
    let paths: Vec<_> = match usual {
        true => standard.map(|name| under(root, format!("/{name}").as_bytes())).into(),
        false => args.0.operands.iter().map(|file| under(root, file.as_bytes())).collect(),
    };
    let etc = etc_of(&paths, standard);
    if let Some(root) = etc.as_deref().filter(|root| ac::journal::unfinished(root)) {
        // The files are looked at when they are of one set again, with -r too.
        let previous = deferred()?;
        let whole = trusted(root).and_then(|()| Ok(ac::Lock::acquire_prefix(root).map(drop)?));
        previous.restore().map_err(ioerr)?;
        whole.map_err(|why| why.turned(Kind::Status(4)))?;
    }
    let mut files = Vec::new();
    if usual {
        for name in standard {
            match Lines::read(root, &Path::new("/").join(name)) {
                Ok(file) => files.push(file),
                // A system need not have shadowed passwords.
                Err(e) if e.kind() == io::ErrorKind::NotFound && !files.is_empty() => {}
                Err(_) => return Err(Kind::Status(3).with(format!("cannot open /{name}"))),
            }
        }
    }
    for file in &args.0.operands {
        let cannot = |_| Kind::Status(3).with(format!("cannot open {}", bu_diag::option_value(file)));
        files.push(Lines::read(root, Path::new(file)).map_err(cannot)?);
    }
    let read_only = args.has("read-only");
    let mut s = Session {
        read_only,
        wrong: false,
    };
    if !read_only {
        // Someone else's lock is known before the first question.
        locked(etc.as_deref(), &files, || Ok(())).map_err(|why| match why.kind {
            Kind::Other => {
                let then = format!("cannot lock {}; try again later.", files[0].shown());
                why.turned(Kind::Status(4)).and(then)
            }
            _ => why,
        })?;
    }
    match (tool, args.has("sort")) {
        ("pwck", true) => sort(&mut files, passwd_row, shadow_row),
        (_, true) => sort(&mut files, group_row, gshadow_row),
        ("pwck", false) => passwd(&mut s, args, root, &mut files)?,
        (_, false) => group(&mut s, args, root, &mut files)?,
    }
    let changed = files.iter().any(|file| file.changed);
    if changed {
        let result = locked(etc.as_deref(), &files, || write(&files, false));
        if etc.as_deref().is_some_and(|etc| is_live(etc).is_ok_and(|live| live)) {
            ac::audit(Path::new("/"), tool, "-", result.is_ok());
        }
        result?;
    }
    if !s.wrong {
        return Ok(());
    }
    s.say(match changed {
        true => format!("{tool}: the files have been updated"),
        false => format!("{tool}: no changes"),
    })?;
    // The report is on standard output already.
    Err(Kind::Status(2).with(""))
}
