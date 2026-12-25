//! The files that a case starts with. All of a fixture is checked before any of it is
//! made, so a mistake leaves nothing behind.
use crate::{Fields, Json};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The most bytes that the files of a fixture can have together.
const LARGEST: u64 = 16 * 1024 * 1024;

/// Paths are sorted by their parts, so a folder comes before what it holds.
pub struct Fixture(BTreeMap<PathBuf, Entry>);

enum Entry {
    Directory(Attributes),
    File(Contents, Attributes),
    Symlink(OsString),
}

struct Attributes {
    mode: u32,
    modified: Option<SystemTime>,
}

struct Contents {
    unit: Vec<u8>,
    repeat: u64,
    /// Whether `{uid}` and `{gid}` in the unit stand for the owner of the file.
    owner_ids: bool,
    parts: Vec<(u64, Vec<u8>)>,
}

impl Fixture {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut fields = Fields::new(Json::parse(text)?)?;
        let rows = fields.array("entries")?;
        fields.finish()?;
        let mut entries = BTreeMap::new();
        let mut room = LARGEST;
        for (index, row) in rows.into_iter().enumerate() {
            let number = index + 1;
            let mut fields = Fields::new(row).map_err(|e| format!("entry {number}: {e}"))?;
            let path = fields.native("path").map_err(|e| format!("entry {number}: {e}"))?;
            let path = PathBuf::from(path);
            let entry = relative(&path)
                .and_then(|()| Entry::parse(fields, &mut room))
                .map_err(|e| format!("entry {number}, {path:?}: {e}"))?;
            if entries.contains_key(&path) {
                return Err(format!("entry {number}, {path:?}: the path is there twice"));
            }
            entries.insert(path, entry);
        }
        for path in entries.keys() {
            let parent = path.parent().filter(|parent| !parent.as_os_str().is_empty());
            if let Some(parent) = parent {
                if !matches!(entries.get(parent), Some(Entry::Directory(_))) {
                    return Err(format!("{path:?}: {parent:?} is not an entry of kind directory"));
                }
            }
        }
        Ok(Self(entries))
    }

    /// Make the files in `root`, a folder with nothing in it. An error of the system comes
    /// back as it is: its number tells the runner that a host cannot have such a name.
    pub fn materialize(&self, root: &Path) -> io::Result<()> {
        let empty = fs::symlink_metadata(root).is_ok_and(|found| found.is_dir())
            && fs::read_dir(root).is_ok_and(|mut names| names.next().is_none());
        if !empty {
            let reason = format!("{root:?} is not an empty directory");
            return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
        }
        for (path, entry) in &self.0 {
            entry.make(&root.join(path))?;
        }
        // A folder can refuse new files once it has its own mode, and takes a new time with
        // each of them, so it gets both when all it holds is done.
        for (path, entry) in self.0.iter().rev() {
            if let Entry::Directory(attributes) = entry {
                attributes.set(&File::open(root.join(path))?)?;
            }
        }
        Ok(())
    }
}

/// Check that a path leads to one place below the root.
fn relative(path: &Path) -> Result<(), String> {
    let mut parts = path.as_os_str().as_bytes().split(|&byte| byte == b'/');
    if parts.any(|part| matches!(part, b"" | b"." | b"..")) {
        return Err("the path is absolute, or has an empty, \".\", or \"..\" part".into());
    }
    Ok(())
}

impl Entry {
    /// Read the fields after the path. The file takes its size from `room`.
    fn parse(mut fields: Fields, room: &mut u64) -> Result<Self, String> {
        let kind = fields.required_string("kind")?;
        let entry = match kind.as_str() {
            "directory" => Self::Directory(Attributes::parse(&mut fields, 0o755)?),
            "file" => {
                let contents = Contents::parse(&mut fields)?;
                // The numbers of an owner have at most 10 digits, those of u32::MAX.
                *room = contents
                    .length(10)
                    .and_then(|length| room.checked_sub(length))
                    .ok_or_else(|| format!("the files have more than {LARGEST} bytes in all"))?;
                Self::File(contents, Attributes::parse(&mut fields, 0o644)?)
            }
            "symlink" => Self::Symlink(fields.native("target")?),
            _ => return Err(format!("unknown kind {kind:?}")),
        };
        fields.finish()?;
        Ok(entry)
    }

    fn make(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Directory(_) => {
                const OURS: u32 = 0o700;
                DirBuilder::new().mode(OURS).create(path)?;
                // The umask can take away even that.
                fs::set_permissions(path, Permissions::from_mode(OURS))
            }
            Self::File(contents, attributes) => {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                let owner = file.metadata()?;
                file.write_all(&contents.bytes(owner.uid(), owner.gid()))?;
                attributes.set(&file)
            }
            Self::Symlink(target) => symlink(target, path),
        }
    }
}

impl Attributes {
    fn parse(fields: &mut Fields, mode: u32) -> Result<Self, String> {
        let mode = match fields.string("mode")? {
            None => mode,
            Some(digits) => octal(&digits)
                .ok_or_else(|| format!("mode {digits:?} is not an octal number up to 7777"))?,
        };
        let modified = match fields.integer("mtime")? {
            None => None,
            Some(seconds) => Some(
                SystemTime::UNIX_EPOCH
                    .checked_add(Duration::from_secs(seconds))
                    .ok_or_else(|| format!("mtime {seconds} is too large"))?,
            ),
        };
        Ok(Self { mode, modified })
    }

    /// Set the mode after the contents, since a write can clear bits of it, and the time
    /// last.
    fn set(&self, file: &File) -> io::Result<()> {
        file.set_permissions(Permissions::from_mode(self.mode))?;
        match self.modified {
            Some(time) => file.set_modified(time),
            None => Ok(()),
        }
    }
}

fn octal(digits: &str) -> Option<u32> {
    // from_str_radix alone would take a sign too.
    let plain = digits.bytes().all(|b| b.is_ascii_digit());
    let mode = u32::from_str_radix(digits, 8).ok()?;
    (plain && mode <= 0o7777).then_some(mode)
}

impl Contents {
    fn parse(fields: &mut Fields) -> Result<Self, String> {
        let text = fields.string("text")?;
        let hex = fields.string("hex")?;
        let owner_ids = fields.boolean("owner_ids")?;
        if owner_ids && text.is_none() {
            return Err("owner_ids needs text".into());
        }
        let unit = match (text, hex) {
            (Some(_), Some(_)) => return Err("both text and hex".into()),
            (Some(text), None) => text.into_bytes(),
            (None, Some(hex)) => decode_hex(&hex)?,
            (None, None) => Vec::new(),
        };
        let mut contents = Self {
            unit,
            repeat: fields.integer("repeat")?.unwrap_or(1),
            owner_ids,
            parts: Vec::new(),
        };
        if !fields.0.contains_key("parts") {
            return Ok(contents);
        }
        for part in fields.array("parts")? {
            let mut fields = Fields::new(part).map_err(|e| format!("parts: {e}"))?;
            let start = fields.integer("at")?.ok_or("a part without at")?;
            let bytes = decode_hex(&fields.required_string("hex")?)?;
            fields.finish()?;
            // It has to be inside whatever the owner is, also with numbers of one digit.
            let end = start.checked_add(bytes.len() as u64);
            if end.is_none_or(|end| contents.length(1).is_some_and(|length| end > length)) {
                return Err(format!("the part at {start} goes past the end of the file"));
            }
            contents.parts.push((start, bytes));
        }
        Ok(contents)
    }

    /// The length if each number of the owner has so many digits, or `None` if it is more
    /// than a u64.
    fn length(&self, digits: usize) -> Option<u64> {
        let number = "1".repeat(digits);
        (self.unit(&number, &number).len() as u64).checked_mul(self.repeat)
    }

    fn unit(&self, uid: &str, gid: &str) -> Vec<u8> {
        if !self.owner_ids {
            return self.unit.clone();
        }
        let mut out = Vec::with_capacity(self.unit.len());
        let mut rest = self.unit.as_slice();
        while let Some((&first, after)) = rest.split_first() {
            let field = [(b"{uid}", uid), (b"{gid}", gid)]
                .into_iter()
                .find(|(field, _)| rest.starts_with(*field));
            if let Some((field, number)) = field {
                out.extend_from_slice(number.as_bytes());
                rest = &rest[field.len()..];
            } else {
                out.push(first);
                rest = after;
            }
        }
        out
    }

    fn bytes(&self, uid: u32, gid: u32) -> Vec<u8> {
        // `parse` has seen that all of this is at most LARGEST.
        let mut bytes = self
            .unit(&uid.to_string(), &gid.to_string())
            .repeat(self.repeat as usize);
        for (start, part) in &self.parts {
            let start = *start as usize;
            bytes[start..start + part.len()].copy_from_slice(part);
        }
        bytes
    }
}

/// The bytes that pairs of hexadecimal digits stand for.
pub(super) fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    let digit = |byte: u8| char::from(byte).to_digit(16);
    hex.as_bytes()
        .chunks(2)
        .map(|pair| match *pair {
            [high, low] => Some((digit(high)? << 4 | digit(low)?) as u8),
            _ => None,
        })
        .collect::<Option<_>>()
        .ok_or_else(|| format!("{hex:?} is not pairs of hexadecimal digits"))
}
