use crate::names::alike;
use bu_messages::tr;
use bu_sys::{Entry as Place, Status};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::File,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Where the last name of `path` is: in the open directory, if there is one.
pub(crate) fn place<'a>(dir: Option<&'a File>, path: &'a Path) -> Place<'a> {
    match (dir, path.file_name()) {
        (Some(dir), Some(name)) => Place {
            parent: Some(dir),
            name: Path::new(name),
        },
        _ => Place {
            parent: None,
            name: path,
        },
    }
}
pub(crate) fn status(place: &Place) -> io::Result<Option<Status>> {
    match place.status() {
        Ok(status) => Ok(Some(status)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
/// Rename unless there is something at `to`, which is the error AlreadyExists.
pub(crate) fn move_new(from: &Place, to: &Place) -> io::Result<()> {
    match from.rename_new(to) {
        // Not every file system can do this in one step, so look once more there.
        Err(e) if crate::attributes::unsupported(&e) || e.kind() == io::ErrorKind::InvalidInput => {
            match status(to)? {
                Some(_) => Err(io::ErrorKind::AlreadyExists.into()),
                None => from.rename(to),
            }
        }
        renamed => renamed,
    }
}
/// The same for paths.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    move_new(&place(None, from), &place(None, to))
}

#[derive(Default, Clone, Debug)]
pub enum Backup {
    #[default]
    None,
    Simple(OsString),
    Existing(OsString),
    Numbered,
}

const CONTROLS: bu_choice::Choices = &[
    &["none", "off"],
    &["simple", "never"],
    &["existing", "nil"],
    &["numbered", "t"],
];

impl Backup {
    /// Call only when backups were requested. Explicit arguments win over the environment.
    pub fn from_env(method: Option<&OsStr>, suffix: Option<&OsStr>) -> io::Result<Self> {
        let method = method.filter(|method| !method.is_empty());
        let explicit = method.is_some();
        let control = env::var_os("VERSION_CONTROL");
        let suffix = suffix
            .map(OsStr::to_owned)
            .or_else(|| env::var_os("SIMPLE_BACKUP_SUFFIX"))
            .filter(|s| !s.is_empty() && !s.as_bytes().contains(&b'/'))
            .unwrap_or_else(|| "~".into());
        let kind = match explicit {
            true => tr!("backup type"),
            false => "$VERSION_CONTROL".into(),
        };
        let method = method
            .or(control.as_deref())
            .filter(|method| !method.is_empty())
            .unwrap_or(OsStr::new("existing"));
        Ok(match bu_choice::choose(&kind, method, CONTROLS) {
            Ok("none") => Self::None,
            Ok("simple") => Self::Simple(suffix),
            Ok("existing") => Self::Existing(suffix),
            Ok(_) => Self::Numbered,
            Err(text) => return Err(io::Error::new(io::ErrorKind::InvalidInput, text)),
        })
    }

    pub fn name(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        self.name_in(None, path)
    }
    /// The same for a file in an open directory, whatever has the name of that by now.
    pub(crate) fn name_in(&self, dir: Option<&File>, path: &Path) -> io::Result<Option<PathBuf>> {
        let Some(name) = path.file_name() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let suffix = match self {
            Self::None => return Ok(None),
            Self::Simple(s) => s.clone(),
            Self::Existing(_) | Self::Numbered => {
                let mut highest = String::new();
                let more = |number: &str, than: &str| (number.len(), number) > (than.len(), than);
                // The disk can take these for a backup of this file all the same.
                let mut others = Vec::new();
                visit(dir, path, |entry| {
                    if let Some((stem, number)) = numbered(entry) {
                        if stem == name && more(number, &highest) {
                            highest = number.to_owned();
                        } else if stem != name && alike(stem, name) {
                            others.push(number.to_owned());
                        }
                    }
                })?;
                for number in others {
                    // Then ours leads there too.
                    let ours = with(path, name, format!(".~{number}~").as_ref());
                    if more(&number, &highest) && status(&place(dir, &ours))?.is_some() {
                        highest = number;
                    }
                }
                match self {
                    Self::Existing(s) if highest.is_empty() => s.clone(),
                    _ => loop {
                        highest = next(highest);
                        let suffix = OsString::from(format!(".~{highest}~"));
                        // On a file system that takes no account of case, the backup of
                        // another spelling can have the name.
                        let next = with(path, name, &suffix);
                        if status(&place(dir, &next))?.is_none() {
                            break suffix;
                        }
                    },
                }
            }
        };
        if suffix.is_empty() || suffix.as_bytes().contains(&b'/') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Some(with(path, name, &suffix)))
    }

    /// Give the file at `path` the name of its backup. If another program takes a free name
    /// first, the error is AlreadyExists, and `name` has the next one.
    pub fn set_aside(&self, path: &Path, saved: &Path) -> io::Result<()> {
        self.set_aside_in(None, path, saved, true)
    }
    /// The same in an open directory. `taken` is whether `saved` can lead to something.
    pub(crate) fn set_aside_in(
        &self,
        dir: Option<&File>,
        path: &Path,
        saved: &Path,
        taken: bool,
    ) -> io::Result<()> {
        let (from, to) = (place(dir, path), place(dir, saved));
        if taken && self.replaces(path, saved) && status(&to)?.is_some() {
            return from.rename(&to).map_err(|e| match e.kind() {
                // XFS says so of a directory that is not empty.
                io::ErrorKind::AlreadyExists => io::ErrorKind::DirectoryNotEmpty.into(),
                _ => e,
            });
        }
        match move_new(&from, &to) {
            // FAT drivers can find a name by another spelling in one call and not in the next, and
            // trying again would not end.
            Err(e)
                if e.kind() == io::ErrorKind::NotFound && status(&from)?.is_some()
                    || e.kind() == io::ErrorKind::AlreadyExists && status(&to)?.is_none() =>
            {
                Err(io::ErrorKind::Unsupported.into())
            }
            moved => moved,
        }
    }

    /// Whether the backup `saved` of `path` takes the place of an earlier one. A numbered
    /// backup never does.
    fn replaces(&self, path: &Path, saved: &Path) -> bool {
        match self {
            Self::None | Self::Numbered => false,
            Self::Simple(suffix) | Self::Existing(suffix) => path
                .file_name()
                .is_some_and(|name| with(path, name, suffix) == saved),
        }
    }
}
/// The name of a file and the number of its backup, if this is the name of one.
fn numbered(backup: &OsStr) -> Option<(&OsStr, &str)> {
    let name = backup.as_bytes().strip_suffix(b"~")?;
    let digits = name.iter().rev().take_while(|b| b.is_ascii_digit()).count();
    let (stem, number) = name.split_at(name.len() - digits);
    let number = std::str::from_utf8(number).ok()?;
    let stem = stem.strip_suffix(b".~")?;
    (!number.is_empty() && !number.starts_with('0')).then(|| (OsStr::from_bytes(stem), number))
}
/// Give `each` the names beside `path`. A folder that is not there yet has none. This comes for
/// each file that gets a backup, so it makes no list.
fn visit(dir: Option<&File>, path: &Path, mut each: impl FnMut(&OsStr)) -> io::Result<()> {
    // The open directory may be a handle that cannot be read.
    let here = Place {
        parent: dir,
        name: dir.map_or(crate::tree::parent(path), |_| Path::new(".")),
    };
    let here = match here.open_read(true, true) {
        Err(e) if dir.is_none() && e.kind() == io::ErrorKind::NotFound => return Ok(()),
        here => here?,
    };
    bu_sys::visit_names(&here, |name, _, _| {
        each(name);
        Ok(true)
    })
}
fn with(path: &Path, name: &OsStr, suffix: &OsStr) -> PathBuf {
    let mut backup = name.to_owned();
    backup.push(suffix);
    path.with_file_name(backup)
}
/// The number after one of any length.
fn next(number: String) -> String {
    let mut digits = number.into_bytes();
    let mut carry = true;
    for digit in digits.iter_mut().rev() {
        if *digit != b'9' {
            *digit += 1;
            carry = false;
            break;
        }
        *digit = b'0';
    }
    if carry {
        digits.insert(0, b'1')
    }
    String::from_utf8(digits).expect("decimal digits")
}

#[test]
fn native_backup_suffix() {
    let suffix = std::ffi::OsStr::from_bytes(b".\xff");
    let policy = Backup::from_env(Some("simple".as_ref()), Some(suffix)).unwrap();
    let path = Path::new(std::ffi::OsStr::from_bytes(b"x\xfe"));
    assert_eq!(
        policy.name(path).unwrap().unwrap().as_os_str().as_bytes(),
        b"x\xfe.\xff"
    );
}
