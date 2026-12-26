//! The files that a case starts with. All of a fixture is checked before any of it is
//! made, so a mistake leaves nothing behind.
use crate::{Fields, Json};
use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, FileTimes, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{symlink, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The most bytes that the files of a fixture can have together.
const LARGEST: u64 = 16 * 1024 * 1024;

/// What to make, sorted by the parts of the paths. So a folder is right before all that it
/// holds, at any depth, and one walk goes into each folder and out of it once.
pub struct Fixture(Vec<Item>);

struct Item {
    path: PathBuf,
    what: What,
}

enum What {
    Folder { last: Last },
    Bytes { piece: Piece, times: u64, patches: Vec<Patch>, last: Last },
    Link { to: OsString },
}

/// What is set last, when nothing more is written.
struct Last {
    permissions: Permissions,
    stamps: Option<FileTimes>,
}

/// What the contents of a file repeat.
enum Piece {
    Fixed(Vec<u8>),
    /// Text in which `{uid}` and `{gid}` stand for the owner of the file.
    Owned(String),
}

/// Bytes that replace others of the repeated contents.
struct Patch {
    at: u64,
    bytes: Vec<u8>,
}

impl Fixture {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut fields = Fields::new(Json::parse(text)?)?;
        let rows = fields.array("entries")?;
        fields.finish()?;
        let mut items = Vec::with_capacity(rows.len());
        let mut room = LARGEST;
        for (index, row) in rows.into_iter().enumerate() {
            let number = index + 1;
            let mut fields = Fields::new(row).map_err(|e| format!("entry {number}: {e}"))?;
            let path = fields.native("path").map_err(|e| format!("entry {number}: {e}"))?;
            let path = PathBuf::from(path);
            let what = relative(&path)
                .and_then(|()| What::parse(fields, &mut room))
                .map_err(|e| format!("entry {number}, {path:?}: {e}"))?;
            items.push(Item { path, what });
        }
        items.sort_by(|one, other| one.path.cmp(&other.path));
        if let Some(pair) = items.windows(2).find(|pair| pair[0].path == pair[1].path) {
            return Err(format!("{:?}: the path is there twice", pair[0].path));
        }
        // The folders from the root to where the walk is. Nothing can be made in a link, or in
        // a folder that the fixture does not name.
        let mut around = vec![Path::new("")];
        for Item { path, what } in &items {
            let holder = path.parent().unwrap_or(Path::new(""));
            while around.pop_if(|folder| !holder.starts_with(folder)).is_some() {}
            if around.last() != Some(&holder) {
                return Err(format!("{path:?}: {holder:?} is not an entry of kind directory"));
            }
            if let What::Folder { .. } = what {
                around.push(path);
            }
        }
        Ok(Self(items))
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
        // A folder can refuse new files once it has its own mode, and takes a new time with
        // each of them. So the walk sets both when it leaves the folder.
        let mut around: Vec<(&Path, &Last)> = Vec::new();
        for Item { path, what } in &self.0 {
            while let Some((folder, last)) = around.pop_if(|(folder, _)| !path.starts_with(folder)) {
                last.set(&File::open(root.join(folder))?)?;
            }
            what.make(&root.join(path))?;
            if let What::Folder { last } = what {
                around.push((path, last));
            }
        }
        while let Some((folder, last)) = around.pop() {
            last.set(&File::open(root.join(folder))?)?;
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

impl What {
    /// Read the fields after the path. The file takes its size from `room`.
    fn parse(mut fields: Fields, room: &mut u64) -> Result<Self, String> {
        let kind = fields.required_string("kind")?;
        let what = match kind.as_str() {
            "directory" => Self::Folder { last: Last::parse(&mut fields, 0o755)? },
            "file" => Self::file(&mut fields, room)?,
            "symlink" => Self::Link { to: fields.native("target")? },
            _ => return Err(format!("unknown kind {kind:?}")),
        };
        fields.finish()?;
        Ok(what)
    }

    fn file(fields: &mut Fields, room: &mut u64) -> Result<Self, String> {
        let piece = Piece::parse(fields)?;
        let times = fields.integer("repeat")?.unwrap_or(1);
        // An owner's number has at least one digit, and at most the 10 of u32::MAX. Such a
        // file is `None` when it has more bytes than a u64 can count.
        let length = |digits: usize| {
            let number = "1".repeat(digits);
            (piece.bytes(&number, &number).len() as u64).checked_mul(times)
        };
        *room = length(10)
            .and_then(|longest| room.checked_sub(longest))
            .ok_or_else(|| format!("the files have more than {LARGEST} bytes in all"))?;
        let mut patches = Vec::new();
        if fields.0.contains_key("parts") {
            // A part has to be inside whatever the owner is.
            let shortest = length(1).unwrap_or(0);
            for part in fields.array("parts")? {
                let patch = Patch::parse(part)?;
                let after = shortest.checked_sub(patch.at);
                if after.is_none_or(|after| after < patch.bytes.len() as u64) {
                    return Err(format!("the part at {} goes past the end of the file", patch.at));
                }
                patches.push(patch);
            }
        }
        Ok(Self::Bytes { piece, times, patches, last: Last::parse(fields, 0o644)? })
    }

    fn make(&self, path: &Path) -> io::Result<()> {
        match self {
            Self::Folder { .. } => {
                const OURS: u32 = 0o700;
                DirBuilder::new().mode(OURS).create(path)?;
                // The umask can take away even that.
                fs::set_permissions(path, Permissions::from_mode(OURS))
            }
            Self::Bytes { piece, times, patches, last } => {
                let mut file = OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(path)?;
                let owner = file.metadata()?;
                let (uid, gid) = (owner.uid().to_string(), owner.gid().to_string());
                // `parse` has seen that all of this is at most LARGEST.
                let mut contents = piece.bytes(&uid, &gid).repeat(*times as usize);
                for Patch { at, bytes } in patches {
                    contents[*at as usize..][..bytes.len()].copy_from_slice(bytes);
                }
                file.write_all(&contents)?;
                last.set(&file)
            }
            Self::Link { to } => symlink(to, path),
        }
    }
}

impl Last {
    /// Read the mode, which is `usual` unless the entry has one, and the time.
    fn parse(fields: &mut Fields, usual: u32) -> Result<Self, String> {
        let mode = match fields.string("mode")? {
            Some(digits) => octal(&digits)
                .ok_or_else(|| format!("mode {digits:?} is not an octal number up to 7777"))?,
            None => usual,
        };
        let mut stamps = None;
        if let Some(seconds) = fields.integer("mtime")? {
            let since = Duration::from_secs(seconds);
            let time = SystemTime::UNIX_EPOCH.checked_add(since);
            let time = time.ok_or_else(|| format!("mtime {seconds} is too large"))?;
            stamps = Some(FileTimes::new().set_modified(time));
        }
        Ok(Self { permissions: Permissions::from_mode(mode), stamps })
    }

    /// Give an open file its time and its mode. A write would change the first, and can clear
    /// bits of the second.
    fn set(&self, file: &File) -> io::Result<()> {
        if let Some(stamps) = self.stamps {
            file.set_times(stamps)?;
        }
        file.set_permissions(self.permissions.clone())
    }
}

fn octal(digits: &str) -> Option<u32> {
    // from_str_radix alone would take a sign too.
    let plain = digits.bytes().all(|b| b.is_ascii_digit());
    let mode = u32::from_str_radix(digits, 8).ok()?;
    (plain && mode <= 0o7777).then_some(mode)
}

impl Piece {
    fn parse(fields: &mut Fields) -> Result<Self, String> {
        let owned = fields.boolean("owner_ids")?;
        match (fields.string("text")?, fields.string("hex")?) {
            (Some(_), Some(_)) => Err("both text and hex".into()),
            (Some(text), None) if owned => Ok(Self::Owned(text)),
            _ if owned => Err("owner_ids needs text".into()),
            (Some(text), None) => Ok(Self::Fixed(text.into_bytes())),
            (None, Some(hex)) => decode_hex(&hex).map(Self::Fixed),
            (None, None) => Ok(Self::Fixed(Vec::new())),
        }
    }

    fn bytes(&self, uid: &str, gid: &str) -> Vec<u8> {
        match self {
            Self::Fixed(bytes) => bytes.clone(),
            Self::Owned(text) => text.replace("{uid}", uid).replace("{gid}", gid).into_bytes(),
        }
    }
}

impl Patch {
    fn parse(part: Json) -> Result<Self, String> {
        let mut fields = Fields::new(part).map_err(|e| format!("parts: {e}"))?;
        let at = fields.integer("at")?.ok_or("a part without at")?;
        let bytes = decode_hex(&fields.required_string("hex")?)?;
        fields.finish()?;
        Ok(Self { at, bytes })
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
