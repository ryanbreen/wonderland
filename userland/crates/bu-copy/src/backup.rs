use std::{
    env,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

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
        let kind = if explicit {
            "backup type"
        } else {
            "$VERSION_CONTROL"
        };
        let method = method
            .or(control.as_deref())
            .filter(|method| !method.is_empty())
            .unwrap_or(OsStr::new("existing"));
        Ok(match bu_choice::choose(kind, method, CONTROLS) {
            Ok("none") => Self::None,
            Ok("simple") => Self::Simple(suffix),
            Ok("existing") => Self::Existing(suffix),
            Ok(_) => Self::Numbered,
            Err(text) => return Err(io::Error::new(io::ErrorKind::InvalidInput, text)),
        })
    }

    pub fn name(&self, path: &Path) -> io::Result<Option<PathBuf>> {
        let Some(name) = path.file_name() else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        let suffix = match self {
            Self::None => return Ok(None),
            Self::Simple(s) => s.clone(),
            Self::Existing(_) | Self::Numbered => {
                let dir = path
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .unwrap_or(Path::new("."));
                let mut highest = String::new();
                // A folder that is not there yet has no backups.
                let entries = match fs::read_dir(dir) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                    entries => Some(entries?),
                };
                for entry in entries.into_iter().flatten() {
                    let entry = entry?.file_name();
                    if let Some(number) = entry
                        .as_bytes()
                        .strip_prefix(name.as_bytes())
                        .and_then(|s| s.strip_prefix(b".~"))
                        .and_then(|s| std::str::from_utf8(s).ok())
                        .and_then(|s| s.strip_suffix('~'))
                    {
                        if !number.starts_with('0')
                            && !number.is_empty()
                            && number.bytes().all(|b| b.is_ascii_digit())
                            && (number.len(), number) > (highest.len(), highest.as_str())
                        {
                            highest = number.to_owned();
                        }
                    }
                }
                match self {
                    Self::Existing(s) if highest.is_empty() => s.clone(),
                    _ => loop {
                        highest = next(highest);
                        let suffix = OsString::from(format!(".~{highest}~"));
                        // On a file system that takes no account of case, the backup of
                        // another spelling can have the name.
                        if with(path, name, &suffix).symlink_metadata().is_err() {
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

    /// Whether the backup `saved` of `path` takes the place of an earlier one. A numbered
    /// backup never does.
    pub(crate) fn replaces(&self, path: &Path, saved: &Path) -> bool {
        match self {
            Self::None | Self::Numbered => false,
            Self::Simple(suffix) | Self::Existing(suffix) => path
                .file_name()
                .is_some_and(|name| with(path, name, suffix) == saved),
        }
    }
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
