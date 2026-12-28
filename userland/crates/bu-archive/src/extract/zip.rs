//! Where unzip puts its files. Each part of a name is opened by itself, below
//! the extraction directory. A link to a directory is followed, unless this run made it or made
//! a directory where it is now. A file gets its
//! name when all of it is written, so nothing damaged takes a good file's place.
use super::*;
use crate::zip::Note;
use std::cell::RefCell;
use std::hash::{BuildHasher, RandomState};

type Outcome<T> = std::result::Result<T, Note>;
/// A device and an inode.
type Identity = (u64, u64);
/// What a run made, also for the archives after the one that has it.
#[derive(Default)]
pub(crate) struct Made {
    /// No member goes through one of these.
    links: BTreeSet<Identity>,
    /// By name. Somebody else can put a link or another directory in the place of one, and
    /// that must not get its files, its mode, or its owner.
    dirs: RefCell<BTreeMap<Vec<u8>, Identity>>,
}

pub(crate) struct Destination {
    /// What stands in front of a member's name in a message.
    prefix: Vec<u8>,
    /// Without one, no file is there, and none is made.
    root: Option<File>,
    mask: u32,
    /// The directories made here. They get their attributes last, because each
    /// file changes a directory's time and needs its write permission.
    dirs: BTreeMap<Vec<u8>, Attributes>,
    /// The directory of the last member. It stays open for the next one, because an archive
    /// has the files of a directory in a row, and nothing here takes its place.
    last: RefCell<Option<(Vec<u8>, Rc<File>)>>,
    pub made: Made,
}

/// The open directory of a member, and the last part of its name.
pub(crate) struct Place {
    parent: Rc<File>,
    leaf: CString,
}

/// What a name has already.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Present {
    Nothing,
    Directory,
    /// A link, and whether there is a file behind it.
    Link(bool),
    /// Any other file, and its time.
    File(i64),
}

#[derive(Default)]
pub(crate) struct Attributes {
    pub mode: u32,
    /// The umask limits the mode.
    pub limited: bool,
    pub owner: Option<(u32, u32)>,
    /// The owner in the archive, for whom the set-ID bits of a file are.
    pub recorded: Option<(u32, u32)>,
    /// When it was last read, and when it was last written.
    pub times: Option<(i64, i64)>,
}

fn identity(dir: &File, name: &CStr) -> Result<Identity> {
    entry(dir, name).status().map(|s| (s.st_dev, s.st_ino))
}

/// A message that ends with the reason, on a line of its own.
fn because(start: &[&[u8]], err: &io::Error, status: u8) -> Note {
    let mut text = start.concat();
    text.extend(bu_diag::file_error(err).bytes());
    text.push(b'\n');
    Note(text, status)
}

fn not_owned(uid: u32, gid: u32, name: &[u8], err: &io::Error) -> Note {
    let name = reporting::named(name);
    let ids = format!("warning:  cannot set UID {uid} and/or GID {gid} for ");
    because(&[ids.as_bytes(), &name, b"\n          "], err, 1)
}

/// A problem with one file.
pub(crate) fn trouble(what: &str, name: &[u8], err: &io::Error) -> Note {
    let name = reporting::named(name);
    because(
        &[b"error:  ", what.as_bytes(), b" ", &name, b"\n        "],
        err,
        50,
    )
}

/// A directory can't be made, so the member `whole` stays away.
fn no_directory(shown: &[u8], whole: &[u8], err: &io::Error) -> Note {
    let [shown, whole] = [shown, whole].map(reporting::named);
    let start = [b"checkdir error:  cannot create ", &shown[..], b"\n                 "];
    let mut note = because(&start, err, 2);
    let end = [b"                 unable to process ", &whole[..], b".\n"];
    note.0.extend(end.concat());
    note
}

impl Destination {
    /// Only the last part of `base` is made, as in the reference, and only on request.
    pub fn new(base: &[u8], made: Made, create: bool) -> Outcome<Self> {
        let dir = if base.is_empty() { b"." } else { base };
        let open = || File::open(path(dir)).and_then(|f| f.metadata().map(|m| (f, m.is_dir())));
        let root = match open() {
            Ok((root, true)) => Ok(Some(root)),
            Ok((_, false)) if !create => Ok(None),
            Err(err) if !create && matches!(err.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => Ok(None),
            _ => std::fs::create_dir(path(dir)).and_then(|()| File::open(path(dir))).map(Some),
        };
        let root = root.map_err(|err| {
            let name = reporting::named(base);
            let start = b"checkdir:  cannot create extraction directory: ";
            because(&[start, &name, b"\n           "], &err, 2)
        })?;
        let mask = bu_sys::replace_umask(0);
        bu_sys::replace_umask(mask);
        let mut prefix = base.to_vec();
        if !base.is_empty() && !base.ends_with(b"/") {
            prefix.push(b'/');
        }
        Ok(Self {
            prefix,
            root,
            mask,
            dirs: BTreeMap::new(),
            last: RefCell::new(None),
            made,
        })
    }

    /// The name of a member as the user knows it.
    pub fn named(&self, name: &[u8]) -> Vec<u8> {
        [&self.prefix[..], name].concat()
    }

    /// Open the directory of a member, and make it on request. None: there is
    /// no such directory. The member is `whole` in a message.
    pub fn place(&self, name: &[u8], whole: &[u8], create: bool) -> Outcome<Option<Place>> {
        let slash = name.iter().rposition(|&b| b == b'/');
        let (above, leaf) = name.split_at(slash.map_or(0, |at| at + 1));
        let failed = |err: io::Error| trouble("cannot create", &self.named(name), &err);
        let leaf = CString::new(leaf).map_err(|err| failed(err.into()))?;
        if let Some((_, dir)) = self.last.borrow().as_ref().filter(|last| last.0 == above) {
            return Ok(Some(Place { parent: dir.clone(), leaf }));
        }
        let Some(root) = &self.root else { return Ok(None) };
        let mut dir = root.try_clone().map_err(failed)?;
        let mut shown = self.prefix.clone();
        let parts = above.strip_suffix(b"/").into_iter();
        for part in parts.flat_map(|dir| dir.split(|&b| b == b'/')) {
            shown.extend_from_slice(part);
            let here = shown[self.prefix.len()..].to_vec();
            let name = CString::new(part).map_err(|err| failed(err.into()))?;
            dir = match self.enter(&dir, &name, here, create) {
                Ok(dir) => dir,
                Err(err) if err.kind() == io::ErrorKind::NotFound && !create => return Ok(None),
                Err(err) if err.kind() != io::ErrorKind::AlreadyExists && self.blocked(&dir, &name, &err) => {
                    return Err(in_the_way(&shown, whole))
                }
                Err(err) => return Err(no_directory(&shown, whole, &err)),
            };
            shown.push(b'/');
        }
        let parent = Rc::new(dir);
        *self.last.borrow_mut() = Some((above.to_vec(), parent.clone()));
        Ok(Some(Place { parent, leaf }))
    }

    /// Open a directory in another one. `whole` is its name from the extraction directory.
    fn enter(&self, dir: &File, name: &CStr, whole: Vec<u8>, create: bool) -> Result<File> {
        let made = self.made.dirs.borrow().get(&whole).copied();
        match directory(dir, name, false) {
            Err(err) if create && err.kind() == io::ErrorKind::NotFound => {
                self.make(dir, name, whole)?;
                directory(dir, name, false)
            }
            Err(_) if made.is_none() && self.follows(dir, name) => match entry(dir, name).open_component(true) {
                // The link leads nowhere, and has the name.
                Err(err) if create && err.kind() == io::ErrorKind::NotFound => Err(io::ErrorKind::AlreadyExists.into()),
                behind => behind,
            },
            Ok(found) if made.is_some_and(|made| identity(&found, c".").ok() != Some(made)) => {
                Err(io::Error::other("Another directory has taken its place"))
            }
            result => result,
        }
    }

    fn make(&self, dir: &File, name: &CStr, whole: Vec<u8>) -> Result<()> {
        entry(dir, name).create_directory(0o777)?;
        self.made.dirs.borrow_mut().insert(whole, identity(dir, name)?);
        Ok(())
    }

    /// Whether the name is a link that this run did not make.
    fn follows(&self, dir: &File, name: &CStr) -> bool {
        let status = entry(dir, name).status();
        status.is_ok_and(|s| s.st_mode & TYPE == SYM && !self.made.links.contains(&(s.st_dev, s.st_ino)))
    }

    /// Something other than a directory has the name. Systems differ in the
    /// error for a link.
    fn blocked(&self, dir: &File, name: &CStr, err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::NotADirectory
            || entry(dir, name)
                .status()
                .is_ok_and(|s| s.st_mode & TYPE != DIR)
    }

    /// Make a directory. False: there is one already, which stays as it is.
    pub fn directory(&mut self, name: &[u8], whole: &[u8], attr: Attributes) -> Outcome<bool> {
        let Some(place) = self.place(name, whole, true)? else {
            return Ok(false);
        };
        match self.make(&place.parent, &place.leaf, name.to_vec()) {
            Ok(()) => {
                self.dirs.insert(name.to_vec(), attr);
                Ok(true)
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => match place.look() {
                Present::Directory => Ok(false),
                Present::Link(false) => Err(no_directory(&self.named(name), whole, &err)),
                Present::Link(true) if self.enter(&place.parent, &place.leaf, name.to_vec(), false).is_ok() => Ok(false),
                _ => Err(in_the_way(&self.named(name), whole)),
            },
            Err(err) => Err(no_directory(&self.named(name), whole, &err)),
        }
    }

    /// Give the directories their attributes, the innermost ones first.
    pub fn finish(&self) -> Vec<Note> {
        let mut notes = Vec::new();
        for (name, attr) in self.dirs.iter().rev() {
            // A name inside a directory opens that directory.
            let inside = [name, &b"/."[..]].concat();
            match self.place(&inside, name, false) {
                Ok(Some(place)) => {
                    notes.extend(attr.apply(&place.parent, self.mask, &self.named(name)))
                }
                Ok(None) => (),
                Err(note) => notes.push(note),
            }
        }
        notes
    }
}

/// Part of a member's path is a file or a link.
pub(crate) fn in_the_way(shown: &[u8], whole: &[u8]) -> Note {
    let text = [
        &b"checkdir error:  "[..],
        &reporting::named(shown),
        b" exists but is not directory\n                 unable to process ",
        &reporting::named(whole),
        b".\n",
    ];
    Note(text.concat(), 2)
}

impl Attributes {
    /// The owner comes first, because a change of owner clears the set-ID
    /// bits.
    fn apply(&self, file: &File, mask: u32, name: &[u8]) -> Vec<Note> {
        let mut notes = Vec::new();
        let mut mode = self.mode & if self.limited { !mask } else { !0 };
        if let Some((uid, gid)) = self.owner {
            if let Err(err) = fchown(file, Some(uid), Some(gid)) {
                mode &= !0o6000;
                notes.push(not_owned(uid, gid, name, &err));
            }
        }
        if let (true, Some((uid, gid))) = (mode & 0o6000 != 0, self.recorded) {
            // Each of these bits would be for somebody else in a file of another owner or group.
            let now = file.metadata().ok();
            let same = |then: u32, id: fn(&std::fs::Metadata) -> u32| {
                now.as_ref().is_some_and(|now| now.is_dir() || id(now) == then)
            };
            if !same(uid, std::fs::Metadata::uid) {
                mode &= !0o4000;
            }
            if !same(gid, std::fs::Metadata::gid) {
                mode &= !0o2000;
            }
        }
        let mut set = |what: &str, result: Result<()>| {
            if let Err(err) = result {
                let name = reporting::named(name);
                let start = [b"warning:  cannot set the ", what.as_bytes(), b" of ", &name];
                notes.push(because(&[&start.concat(), b"\n          "], &err, 1));
            }
        };
        set("mode", file.set_permissions(Permissions::from_mode(mode)));
        if let Some((accessed, modified)) = self.times {
            let fd = file.as_raw_fd();
            set(
                "times",
                bu_sys::datetime::set_fd_times(fd, (accessed, 0), (modified, 0)),
            );
        }
        notes
    }
}

impl Place {
    pub fn look(&self) -> Present {
        let here = entry(&self.parent, &self.leaf);
        match here.status() {
            Err(_) => Present::Nothing,
            Ok(s) if s.st_mode & TYPE == DIR => Present::Directory,
            Ok(s) if s.st_mode & TYPE == SYM => Present::Link(here.open_read(true, false).is_ok()),
            Ok(s) => Present::File(s.st_mtime),
        }
    }

    /// Give the file that has the name another one, `NAME~` or `NAME~1` and so
    /// on. `-o` asks for the first in any case.
    pub fn back_up(&self, replace: bool) -> Result<()> {
        let old = entry(&self.parent, &self.leaf);
        let mut n = 0u32;
        loop {
            let mut name = self.leaf.to_bytes().to_vec();
            name.push(b'~');
            if n != 0 {
                name.extend(n.to_string().bytes());
            }
            let name = CString::new(name)?;
            match old.publish(&entry(&self.parent, &name), replace) {
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && !replace => n += 1,
                result => return result,
            }
        }
    }

    /// A name next to this one that nobody can guess and plant a link at.
    fn beside(&self) -> Result<CString> {
        let id = RandomState::new().hash_one(self.leaf.to_bytes());
        Ok(CString::new(format!(".unzip-{id:016x}"))?)
    }

    pub fn create(&self) -> Result<New<'_>> {
        let name = self.beside()?;
        let file = create_new(&self.parent, &name)?;
        Ok(New {
            place: self,
            name,
            file: Some(file),
        })
    }

    /// The note says why the link has another owner than the one it should get.
    pub fn link(
        &self,
        made: &mut Made,
        target: &[u8],
        replace: bool,
        owner: Option<(u32, u32)>,
        shown: &[u8],
    ) -> Result<Option<Note>> {
        let name = self.beside()?;
        install_link(&self.parent, &name, target)?;
        let link = entry(&self.parent, &name);
        let kept = owner.and_then(|(uid, gid)| {
            let err = link.set_owner_nofollow(uid, gid).err()?;
            Some(not_owned(uid, gid, shown, &err))
        });
        New {
            place: self,
            name,
            file: None,
        }
        .publish(replace)?;
        made.links.insert(identity(&self.parent, &self.leaf)?);
        Ok(kept)
    }
}

/// A file or link without its name yet. It goes away unless it gets one.
pub(crate) struct New<'a> {
    place: &'a Place,
    name: CString,
    file: Option<File>,
}
impl New<'_> {
    /// Without `replace`, a file that came in the meantime stays.
    pub fn finish(
        self,
        to: &Destination,
        attr: &Attributes,
        name: &[u8],
        replace: bool,
    ) -> Outcome<Vec<Note>> {
        let notes = match &self.file {
            Some(file) => attr.apply(file, to.mask, name),
            None => Vec::new(),
        };
        self.publish(replace)
            .map(|()| notes)
            .map_err(|err| trouble("cannot create", name, &err))
    }
    fn publish(mut self, replace: bool) -> Result<()> {
        let parent = &self.place.parent;
        entry(parent, &self.name).publish(&entry(parent, &self.place.leaf), replace)?;
        self.name = CString::default();
        Ok(())
    }
}
impl Write for New<'_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.file.as_mut().map_or(Ok(data.len()), |f| f.write(data))
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}
impl Drop for New<'_> {
    fn drop(&mut self) {
        if !self.name.is_empty() {
            let _ = unlink(&self.place.parent, &self.name, false);
        }
    }
}

/// Only a link that was there before is the user's.
#[test]
fn nothing_takes_the_place_of_a_directory_made_here() {
    use std::os::unix::fs::symlink;
    let top = std::env::temp_dir().join(format!("unzip-places-{}", std::process::id()));
    let (base, away) = (top.join("base"), top.join("away"));
    let reset = || {
        let _ = std::fs::remove_dir_all(&top);
        std::fs::create_dir_all(away.join("sub")).unwrap();
        std::fs::set_permissions(&away, Permissions::from_mode(0o700)).unwrap();
        std::fs::create_dir(&base).unwrap();
    };
    let attr = || Attributes { mode: 0o755, ..Attributes::default() };
    let name = base.as_os_str().as_bytes();
    for swap in [
        |away: &Path, site: &Path| symlink(away, site).unwrap(),
        |_: &Path, site: &Path| {
            std::fs::create_dir(site).unwrap();
            std::fs::set_permissions(site, Permissions::from_mode(0o700)).unwrap();
        },
    ] {
        // The first one makes `site` for itself, and the second one for a file in it.
        for is_member in [true, false] {
            reset();
            let mut to = Destination::new(name, Made::default(), true).ok().unwrap();
            if is_member {
                assert!(matches!(to.directory(b"site", b"site", attr()), Ok(true)));
            }
            assert!(matches!(to.place(b"site/a/f", b"site/a/f", true), Ok(Some(_))));
            std::fs::rename(base.join("site"), base.join("old")).unwrap();
            swap(&away, &base.join("site"));
            assert!(to.place(b"site/b/f", b"site/b/f", true).is_err());
            assert_eq!(to.finish().len(), usize::from(is_member));
            // Nor does the next archive go there.
            let to = Destination::new(name, to.made, true).ok().unwrap();
            assert!(to.place(b"site/b/f", b"site/b/f", true).is_err());
            assert_eq!(std::fs::metadata(base.join("site")).unwrap().mode() & 0o777, 0o700);
            assert!(!base.join("site/b").exists());
        }
    }
    reset();
    symlink(&away, base.join("site")).unwrap();
    let to = Destination::new(name, Made::default(), true).ok().unwrap();
    assert!(matches!(to.place(b"site/sub/f", b"site/sub/f", true), Ok(Some(_))));
    std::fs::remove_dir_all(top).unwrap();
}

#[test]
fn a_set_id_bit_is_for_the_owner_in_the_archive() {
    let name = std::env::temp_dir().join(format!("set-id-{}", std::process::id()));
    let file = File::create(&name).unwrap();
    let uid = file.metadata().unwrap().uid();
    let gid = file.metadata().unwrap().gid();
    for (recorded, mode) in [
        (Some((uid, gid)), 0o4755),
        (Some((uid + 1, gid)), 0o755),
        (None, 0o4755),
    ] {
        let attr = Attributes { mode: 0o4755, recorded, ..Attributes::default() };
        assert!(attr.apply(&file, 0, b"f").is_empty());
        assert_eq!(file.metadata().unwrap().mode() & 0o7777, mode, "{recorded:?}");
    }
    std::fs::remove_file(name).unwrap();
}

/// unzip -f has nothing to replace there, and the original ends with 0.
#[test]
fn a_file_is_no_destination() {
    for base in ["Cargo.toml", "Cargo.toml/x", "absent"] {
        let new = |create| Destination::new(base.as_bytes(), Made::default(), create);
        assert!(new(false).is_ok_and(|dest| dest.root.is_none()), "{base}");
        assert!(base == "absent" || new(true).is_err_and(|note| note.1 == 2), "{base}");
    }
}
