//! What is to be checked: the rows of the filesystem table, or what the command
//! line names.
use crate::{joined, say};
use bu_mount::Mount;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Result, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
    },
    path::{Path, PathBuf},
};

pub struct Volume {
    pub path: OsString,
    /// The directory that the table names for it, or its path.
    pub place: OsString,
    pub kind: OsString,
    pub checker: Option<PathBuf>,
    /// The number of the whole disk under it, when it is known to be on one.
    pub disk: Option<(u64, u64)>,
}
impl Volume {
    fn new(path: OsString, place: OsString, kind: OsString) -> Self {
        Self {
            checker: checker(&kind),
            disk: disk(Path::new(&path)),
            path,
            place,
            kind,
        }
    }
    /// The checker of MINIX is part of this program.
    pub fn built_in(&self) -> bool {
        self.kind == "minix"
    }
    /// Whether its checker can show its progress.
    pub fn shows(&self) -> bool {
        matches!(self.kind.as_bytes(), b"ext2" | b"ext3" | b"ext4")
    }
}

/// The checker of a type, in one of the directories of PATH.
fn checker(kind: &OsStr) -> Option<PathBuf> {
    let name = joined("fsck.", kind);
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(&name))
        .find(|path| path.is_file())
}
/// The filesystem types with a checker in Wonderland.
fn checked(kind: &OsStr) -> bool {
    matches!(
        kind.as_bytes(),
        b"minix" | b"ext2" | b"ext3" | b"ext4" | b"vfat" | b"fat"
    )
}
fn has_checker(kind: &OsStr) -> bool {
    checked(kind) || checker(kind).is_some()
}

/// The directory of a block device in sysfs(5).
fn directory((major, minor): (u64, u64)) -> Option<PathBuf> {
    fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()
}
fn disk(path: &Path) -> Option<(u64, u64)> {
    let meta = fs::metadata(path).ok()?;
    if !meta.file_type().is_block_device() {
        return None;
    }
    let mut dir = directory(bu_mount::device(meta.rdev()))?;
    if dir.join("partition").exists() {
        dir.pop();
    }
    // One made of others, as RAID and encryption make it, can be on any disk.
    let mut parts = fs::read_dir(dir.join("slaves")).into_iter().flatten();
    if parts.next().is_some() {
        return None;
    }
    let number = fs::read_to_string(dir.join("dev")).ok()?;
    let (major, minor) = number.trim().split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}
/// The name of this disk, when it is one that turns.
pub fn turning(disk: (u64, u64)) -> Option<OsString> {
    let dir = directory(disk)?;
    let turns = fs::read_to_string(dir.join("queue/rotational")).ok()?;
    (turns.trim() == "1").then(|| dir.file_name().map(OsStr::to_owned))?
}

/// The type of what a path holds.
fn probe(path: &OsStr) -> Result<Option<OsString>> {
    let found = bu_probe::identify(&mut bu_probe::image(Path::new(path), false)?)?;
    Ok(found.iter().find(|s| !s.partition).map(|fs| fs.kind.into()))
}
fn other(path: &OsStr) -> Result<Option<String>> {
    crate::signatures::other(&mut bu_probe::image(Path::new(path), false)?)
}

/// What -t selects: types, and options of the table.
#[derive(Default)]
pub struct Types {
    kinds: Vec<OsString>,
    /// Whether the types are those to leave out.
    not: bool,
    /// Each option, and whether it has to be there.
    options: Vec<(OsString, bool)>,
}
impl Types {
    pub fn new(list: &OsStr) -> std::result::Result<Self, &'static str> {
        let mut all = Self::default();
        for word in list
            .as_bytes()
            .split(|&b| b == b',')
            .filter(|w| !w.is_empty())
        {
            let rest = word.strip_prefix(b"no").or(word.strip_prefix(b"!"));
            let (not, name) = (rest.is_some(), rest.unwrap_or(word));
            let option = match name {
                b"loop" => Some(name),
                _ => name.strip_prefix(b"opts="),
            };
            if let Some(option) = option {
                let option = OsStr::from_bytes(option).to_owned();
                all.options.push((option, !not));
                continue;
            }
            if !all.kinds.is_empty() && all.not != not {
                return Err("either all types of -t or none begin with 'no' or '!'");
            }
            all.not = not;
            all.kinds.push(OsStr::from_bytes(name).to_owned());
        }
        Ok(all)
    }
    fn select(&self, kind: &OsStr, options: &OsStr) -> bool {
        let has = |wanted: &OsStr| {
            let mut options = options.as_bytes().split(|&b| b == b',');
            options.any(|option| option == wanted.as_bytes())
        };
        (self.kinds.is_empty() || self.kinds.iter().any(|k| k == kind) != self.not)
            && self.options.iter().all(|(o, there)| has(o) == *there)
    }
    /// The one type for a volume that does not tell its own.
    fn only(&self) -> Option<&OsString> {
        match &self.kinds[..] {
            [kind] if !self.not && kind != "auto" => Some(kind),
            _ => None,
        }
    }
}

/// The filesystem table, with each tag that leads to a device as that device.
#[derive(Default)]
pub struct Table {
    rows: Vec<Mount>,
    /// Whether it is the one of the system.
    own: bool,
}
impl Table {
    /// Read /etc/fstab, or the file that FSTAB_FILE names. A missing one is empty,
    /// as for the reference (case no-table).
    pub fn read() -> Result<Self> {
        let named = std::env::var_os("FSTAB_FILE");
        let own = named.is_none();
        let path = named.unwrap_or_else(|| "/etc/fstab".into());
        let mut ignored = |line: usize| {
            let line = format!(": parse error at line {line} -- ignored");
            let _ = say(&[path.as_bytes(), line.as_bytes()]);
        };
        let rows = match bu_mount::read_fstab_with(&path, &mut ignored) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            rows => rows?,
        };
        Ok(Self { rows, own })
    }
    /// What -A checks, in the order of the passes.
    pub fn walk(
        self,
        types: &Types,
        rootless: bool,
        beside_root: bool,
        out: &mut impl Write,
        verbose: bool,
    ) -> Result<Vec<Vec<Volume>>> {
        let mut rows = self.rows;
        rows.retain(|r| {
            r.pass != 0 && !(rootless && r.target == "/") && r.kind != "swap" && r.kind != "ignore"
        });
        let first = |r: &Mount| r.target == "/" && !beside_root;
        rows.sort_by_key(|r| (!first(r), r.pass));
        let mut passes: Vec<(Option<u32>, Vec<Volume>)> = Vec::new();
        for row in rows {
            let pass = (!first(&row)).then_some(row.pass);
            let path = resolved(&row.source).unwrap_or(row.source);
            let mut kind = row.kind;
            // Only what the table leaves open is read here. With a known type the
            // checker opens the volume and reports a failure itself (cases missing
            // and missing-bytes).
            let absent =
                matches!(fs::metadata(&path), Err(e) if e.kind() == io::ErrorKind::NotFound);
            let mut tell = |text: &str| {
                if verbose {
                    out.write_all(path.as_bytes())?;
                    writeln!(out, ": {text}")?;
                }
                Ok::<_, io::Error>(())
            };
            if absent {
                let mut options = row.options.as_bytes().split(|&b| b == b',');
                if options.any(|s| s == b"nofail") {
                    tell("skipping nonexistent device")?;
                    continue;
                }
                tell(
                    "nonexistent device (\"nofail\" fstab option may be used to skip this device)",
                )?;
            }
            // The walk passes over a type without a checker (case unknown-type), and
            // over an unknown one.
            if kind == "auto" {
                let Some(found) = probe(&path).ok().flatten() else {
                    tell("skipping unknown filesystem type")?;
                    continue;
                };
                kind = found;
            }
            if !types.select(&kind, &row.options) || !has_checker(&kind) {
                continue;
            }
            let volume = Volume::new(path, row.target, kind);
            match passes.last_mut() {
                Some((last, volumes)) if *last == pass => volumes.push(volume),
                _ => passes.push((pass, vec![volume])),
            }
        }
        Ok(passes.into_iter().map(|(_, volumes)| volumes).collect())
    }
    /// The volume that a word of the command line names by its path, its label, its
    /// UUID, or the directory where the table mounts it. Without an answer the
    /// status says why.
    pub fn volume(&self, name: &OsStr, types: &Types) -> Result<std::result::Result<Volume, u8>> {
        let named = match resolved(name) {
            Some(device) => device,
            None if bu_probe::tags::split(name).is_some() => {
                say(&[b"couldn't find matching filesystem: ", name.as_bytes()])?;
                return Ok(Err(8));
            }
            None => name.to_owned(),
        };
        let bare = |path: &OsStr| Path::new(path).components().as_path().to_owned();
        let on = self
            .rows
            .iter()
            .find(|r| bare(&r.target) == bare(&named) && r.target != "none");
        let row = on.or_else(|| {
            let mut rows = self.rows.iter();
            rows.find(|r| resolved(&r.source).unwrap_or_else(|| r.source.clone()) == named)
        });
        let path = match on {
            Some(row) => resolved(&row.source).unwrap_or_else(|| row.source.clone()),
            None => named,
        };
        let place = row.map_or_else(|| path.clone(), |row| row.target.clone());
        // The volume tells its own type. Another table than that of the system does not
        // choose the checker of a device that is named here (test operand.rs).
        let hint = row
            .filter(|_| on.is_some() || self.own)
            .map(|row| &row.kind);
        let hint = hint.filter(|kind| *kind != "auto").or(types.only());
        // Of a full path that tells no type, the checker of ext2 says what is wrong, as with
        // the original, which takes no other name for a volume. But a type that is named and does
        // not choose shows that something else is there.
        let guess = name.as_bytes().starts_with(b"/")
            && hint.is_none()
            && row.is_none_or(|row| row.kind == "auto");
        let empty = || !fs::metadata(&path).is_ok_and(|found| !found.is_dir());
        let kind = match (probe(&path), hint) {
            (Ok(Some(kind)), _) => kind,
            (_, Some(kind)) => kind.clone(),
            (Err(_), None) if guess && empty() => "ext2".into(),
            (told, None) => {
                let mut why: Vec<u8> = b"no filesystem found".into();
                // Where an older ext4 was, copies of its superblock can be left, and the checker
                // of ext2 would put it back over what replaced it. So it only gets a volume of
                // which nothing at all is known.
                match told.and_then(|_| other(&path)) {
                    Ok(None) if guess => return Ok(Ok(Volume::new(path, place, "ext2".into()))),
                    Ok(None) => {}
                    Ok(Some(what)) => why.extend([b", but ", what.as_bytes()].concat()),
                    Err(e) => {
                        let text = bu_diag::file_error(&e);
                        say(&[path.as_bytes(), b": ", text.as_bytes()])?;
                        return Ok(Err(8));
                    }
                }
                say(&[path.as_bytes(), b": ", &why, b"; name its type with -t"])?;
                return Ok(Err(8));
            }
        };
        if !has_checker(&kind) {
            let tool = joined("fsck.", &kind);
            say(&[
                tool.as_bytes(),
                b" not found; ",
                path.as_bytes(),
                b" is not checked",
            ])?;
            return Ok(Err(8));
        }
        Ok(Ok(Volume::new(path, place, kind)))
    }
}
/// The device of a tag such as LABEL=home. A path is its own.
fn resolved(source: &OsStr) -> Option<OsString> {
    if bu_probe::tags::split(source).is_none() {
        return Some(source.to_owned());
    }
    bu_probe::tags::device(source).map(PathBuf::into_os_string)
}

#[test]
fn types_and_options_are_told_apart() {
    let has = |list: &str, kind: &str, options: &str| {
        let types = Types::new(OsStr::new(list)).ok();
        types.map(|t| t.select(OsStr::new(kind), OsStr::new(options)))
    };
    // What the original selects from a table.
    assert_eq!(has("ext4,opts=ro", "ext4", "ro,noatime"), Some(true));
    assert_eq!(has("ext4,opts=ro", "ext3", "ro"), Some(false));
    assert_eq!(has("noext4,opts=ro", "ext3", "ro"), Some(true));
    assert_eq!(has("ext4,noopts=ro", "ext4", "ro"), Some(false));
    assert_eq!(has("loop", "ext4", "rw,loop"), Some(true));
    assert_eq!(has("opts=data", "ext3", "data=ordered"), Some(false));
    assert_eq!(has("", "ext3", "rw"), Some(true));
    assert_eq!(has("noext4,ext3", "ext3", "rw"), None);
}
