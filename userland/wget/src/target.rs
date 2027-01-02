//! The local file for a URL. Nothing here follows a symbolic link, and
//! nothing on disk changes before there is something to write.
use super::*;
use std::{
    cell::RefCell,
    collections::{hash_map, HashMap},
    os::{
        fd::AsFd,
        unix::{ffi::OsStringExt, fs::PermissionsExt},
    },
};

use bu_sys::xattr::set as set_attribute;

/// The name of a file in a message. A byte outside UTF-8 is its number there, as
/// in a name between quotes.
#[derive(PartialEq)]
pub(super) struct Name(pub OsString);
impl AsRef<OsStr> for Name {
    fn as_ref(&self) -> &OsStr {
        &self.0
    }
}
impl std::fmt::Display for Name {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for chunk in self.0.as_bytes().utf8_chunks() {
            out.write_str(chunk.valid())?;
            for byte in chunk.invalid() {
                write!(out, "\\{byte:03o}")?;
            }
        }
        Ok(())
    }
}

impl Part for Name {
    fn put(&self, out: &mut Message, form: bu_messages::Form) {
        // What is no letter is in octal already, and `Options::always` does the same with what a
        // terminal obeys.
        raw(self.to_string()).put(out, form);
    }
}

pub(super) fn entry<'a>(parent: &'a Option<File>, name: &'a OsStr) -> Entry<'a> {
    Entry {
        parent: parent.as_ref(),
        name: Path::new(name),
    }
}
/// The names in the directories that this run looked for originals in. One removed
/// by hand leaves a gap in the numbers, so only the whole directory has them all.
#[derive(Default)]
pub(super) struct Listing(RefCell<HashMap<(u64, u64), Vec<OsString>>>);
impl Listing {
    /// Read the directories again when they are needed next.
    pub fn forget(&self) {
        self.0.borrow_mut().clear()
    }
    /// The numbers of the files with this name and a number, in order.
    fn numbers(&self, parent: &Option<File>, name: &OsStr) -> Vec<u64> {
        let find = || -> Result<Vec<u64>> {
            let dir = entry(parent, OsStr::new(".")).open_component(false)?;
            let mut known = self.0.borrow_mut();
            let names = match known.entry(identity(&dir)?) {
                hash_map::Entry::Occupied(names) => names.into_mut(),
                hash_map::Entry::Vacant(place) => {
                    let mut names = bu_sys::directory_names(&dir)?;
                    names.retain(|name| name.as_bytes().windows(6).any(|w| w == b".orig."));
                    names.sort();
                    place.insert(names)
                }
            };
            let start = [name.as_bytes(), b"."].concat();
            let first = names.partition_point(|own| own.as_bytes() < &start[..]);
            let numbers = names[first..]
                .iter()
                .map_while(|own| own.as_bytes().strip_prefix(&start[..]))
                .filter_map(|number| std::str::from_utf8(number).ok()?.parse::<u32>().ok());
            let mut numbers = Vec::from_iter(numbers.map(u64::from));
            numbers.sort_unstable();
            Ok(numbers)
        };
        find().unwrap_or_default()
    }
}
/// The files that -K can have kept of a page, oldest first, and the name for another.
/// What -E added goes, so that page.html comes from page.orig. If something has a name
/// of these already, page.html.orig is next, and then numbers follow. Any of them can
/// be a file that is no original.
pub(super) fn originals(
    listing: &Listing,
    parent: &Option<File>,
    name: &OsStr,
    added: bool,
) -> (Vec<OsString>, OsString) {
    let there = |name: &OsString| entry(parent, name).status().is_ok();
    let named = |name: &[u8]| OsString::from_vec([name, b".orig"].concat());
    let name = name.as_bytes();
    let cut = [&b".html"[..], b".css"].map(|end| name.strip_suffix(end));
    let short = cut.into_iter().flatten().next().filter(|_| added);
    let short = short.map(named);
    let mut kept = Vec::from_iter(short.clone().filter(there));
    let whole = named(name);
    let mut next = 0;
    for index in [0].into_iter().chain(listing.numbers(parent, &whole)) {
        // Those that came since the directory was read follow without a gap.
        for index in next.max(index).. {
            let own = numbered(&whole, index);
            if !there(&own) {
                break;
            }
            kept.push(own);
            next = index + 1;
        }
    }
    let free = numbered(&whole, next);
    let free = short.filter(|_| kept.is_empty()).unwrap_or(free);
    (kept, free)
}
/// Whether the name is that of a directory or of a link to one.
fn folder(parent: &Option<File>, name: &OsStr) -> bool {
    let entry = entry(parent, name);
    entry.status().is_ok_and(|about| {
        about.is_dir() || about.is_symlink() && entry.open_component(true).is_ok()
    })
}
fn identity(file: &File) -> Result<(u64, u64)> {
    let meta = file.metadata()?;
    Ok((meta.dev(), meta.ino()))
}
/// A link that nobody asked to replace.
fn barred() -> io::Error {
    io::Error::other(tr!("A symbolic link has this name, and only --unlink replaces it"))
}
fn numbered(name: &OsStr, index: u64) -> OsString {
    let mut name = name.to_owned();
    if index > 0 {
        name.push(format!(".{index}"));
    }
    name
}
pub(super) fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        tr!("the file changed between two tries"),
    )
}

/// What this run knows about the files it saved.
#[derive(Default)]
pub(super) struct Kept(HashMap<(u64, u64), About>);
#[derive(Clone, Copy, Default)]
struct About {
    /// The whole file is a page of this run.
    page: bool,
    /// A page that shares its name with a directory, stored inside it.
    nested: bool,
}
impl Kept {
    /// Remember a file once its transfer ended, complete or not. `page` says
    /// that the transfer wrote the file or found it up to date.
    pub fn record(&mut self, target: &Target, page: bool) -> Result<()> {
        if let Some(file) = &target.file {
            let about = self.0.entry(identity(file)?).or_default();
            about.page |= page;
            about.nested = target.nested;
        }
        Ok(())
    }
    /// Whether this run saved the file, and so has read its links.
    pub fn has(&self, file: &File) -> Result<bool> {
        Ok(self.0.contains_key(&identity(file)?))
    }
    /// Whether another page of this run needs the file kept as it is. Plain
    /// pages with one local name replace each other, as `/` and `/index.html`
    /// do. A nested page and the directory's own index can differ.
    fn holds(&self, file: &File, nested: bool) -> Result<bool> {
        let about = self.0.get(&identity(file)?);
        Ok(about.is_some_and(|about| nested || about.nested))
    }
    /// A directory needs the name of a page this run saved. Turn the page into
    /// the directory's index.html. Leave other files alone.
    fn make_room(&mut self, parent: &Option<File>, name: &OsStr) -> Result<()> {
        let page = entry(parent, name);
        let id = identity(&page.open_read_nofollow()?)?;
        let Some(about) = self.0.get_mut(&id).filter(|about| about.page) else {
            return Err(io::ErrorKind::NotADirectory.into());
        };
        let mut aside = OsString::new();
        for index in 0.. {
            aside = format!(".wget-{}-{index}", std::process::id()).into();
            match page.publish(&entry(parent, &aside), false) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                result => {
                    result?;
                    break;
                }
            }
        }
        let aside = entry(parent, &aside);
        let made = page.create_directory(0o777);
        let empty = made.is_ok();
        let moved = made.and_then(|()| {
            let directory = Some(page.open_component(false)?);
            aside.publish(&entry(&directory, OsStr::new("index.html")), false)
        });
        if moved.is_err() {
            // Put the page back under its own name.
            if empty {
                let _ = page.remove(true);
            }
            let _ = aside.publish(&page, false);
        }
        about.nested = true;
        moved
    }
}

/// How much went to an output that takes nothing back, and its CRC-64, which
/// tells whether a server sends the same bytes again.
#[derive(Default)]
struct Taken {
    size: u64,
    sum: u64,
}
impl Taken {
    fn add(&mut self, data: &[u8]) {
        self.size += data.len() as u64;
        self.sum = bu_crc::crc64(self.sum, data);
    }
}
/// Write what such an output does not have yet.
struct Onward<'a> {
    out: Box<dyn Write + 'a>,
    taken: &'a mut Taken,
    /// What the server sent again so far, while it is not all of that.
    again: Option<Taken>,
    /// The size that the file has to have in the end, if a reply told it.
    whole: Option<u64>,
}
impl Write for Onward<'_> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if let Some(again) = &mut self.again {
            let left = self.taken.size - again.size;
            let n = left.min(data.len() as u64) as usize;
            again.add(&data[..n]);
            if again.size == self.taken.size {
                if again.sum != self.taken.sum {
                    return Err(changed());
                }
                self.again = None;
            }
            return Ok(n);
        }
        let n = self.out.write(data)?;
        self.taken.add(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        // The file has another size now.
        if self.again.is_some() || self.whole.is_some_and(|size| size != self.taken.size) {
            return Err(changed());
        }
        self.out.flush()
    }
}

/// An output that notes with the first byte it takes what the reply said about the file.
struct Noted<'a, W> {
    out: W,
    version: &'a mut Version,
    coming: &'a mut Version,
}
impl<W: Write> Write for Noted<'_, W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let n = self.out.write(data)?;
        if n > 0 {
            let coming = std::mem::take(self.coming);
            for (own, new) in self.version.iter_mut().zip(coming) {
                *own = own.take().or(new);
            }
        }
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

/// An output that leaves out the start of a file, for --start-pos when the
/// server sends all of it.
struct Later<W>(W, u64);
impl<W: Write> Write for Later<W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        if self.1 == 0 || data.is_empty() {
            return self.0.write(data);
        }
        let n = self.1.min(data.len() as u64);
        self.1 -= n;
        Ok(n as usize)
    }
    fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
}

/// Errors with the text of the system.
const ENOENT: i32 = 2;
const EISDIR: i32 = 21;

/// What replies said about a file: its ETag and Last-Modified fields, which FTP does
/// not have, and its size.
type Version = [Option<Vec<u8>>; 3];

#[derive(Default)]
pub(super) struct Target {
    /// The directory of the file, once that is open.
    parent: Option<File>,
    ready: bool,
    /// The names of the directories below the -P directory.
    pub dirs: Vec<OsString>,
    pub name: OsString,
    /// What a file that does not stay has after its name.
    pub suffix: String,
    pub spare: bool,
    /// Messages leave that out, unless there is a file with the name that is left.
    pub brief: bool,
    /// The name that they have then, once there is a file.
    alias: Option<OsString>,
    /// The name that -A and -R judge, when it is not that of the file.
    pub judged: Option<OsString>,
    /// The file is the output of -O.
    single: bool,
    /// The file belongs to this program, so another run replaces it.
    fixed: bool,
    pub file: Option<File>,
    /// What a link in the place of the file leads to, or a file with other names too.
    /// It can be current, and nothing is written there.
    foreign: Option<File>,
    /// How much of the file is there already.
    pub offset: u64,
    /// Where the output begins in the file, for --start-pos.
    pub lead: u64,
    /// The size of the header before the file, for --save-headers, once that is
    /// there.
    header: Option<u64>,
    pub modified: Option<SystemTime>,
    /// This run wrote to the file.
    pub written: bool,
    /// The output is standard output, a pipe, or a character device. It takes
    /// nothing back, so another try sends it only the rest.
    pub onward: bool,
    /// Standard output without a buffer, as a stream can be a slow one that is
    /// read while it comes.
    stdout: Option<File>,
    taken: Taken,
    /// Of what version the bytes are that this run has put into the output.
    version: Version,
    /// That of the last reply, while no byte of it is there.
    coming: Version,
    /// Where the file starts in the output of -O.
    start: u64,
    /// The file holds a page named like a directory.
    pub nested: bool,
    /// The name ends with what -E added.
    pub added: bool,
}
impl Options {
    /// Whether a download that finds its name taken replaces that file.
    /// Others take the next free number.
    pub fn replaces(&self) -> bool {
        self.resume || self.timestamp || self.tree()
    }
    /// The name of a file as the messages have it.
    pub fn shown(&self, dirs: &[OsString], name: &OsStr) -> Name {
        match &self.output {
            Some(name) => Name(name.clone()),
            None => self.placed(dirs, name),
        }
    }
    /// The same for a file that -O does not take.
    pub fn placed(&self, dirs: &[OsString], name: &OsStr) -> Name {
        Name(OsString::from_vec(self.path(dirs, name)))
    }
    pub fn path(&self, dirs: &[OsString], name: &OsStr) -> Vec<u8> {
        let mut path = Vec::new();
        if let Some(prefix) = &self.prefix {
            let mut prefix = prefix.as_bytes();
            while let [rest @ .., b'/'] = prefix {
                if rest.is_empty() {
                    break;
                }
                prefix = rest;
            }
            path.extend(prefix);
        }
        for part in dirs.iter().map(|dir| &**dir).chain([name]) {
            if !path.is_empty() && !path.ends_with(b"/") {
                path.push(b'/');
            }
            path.extend(part.as_bytes());
        }
        path
    }
}
impl Target {
    /// The file for a URL. Pages `/p` and pages below `/p/` need one name for
    /// a file and a directory in a recursive HTTP download. The page is then
    /// kept as `p/index.html`, whichever comes first. If this run already
    /// filled that name, the later page takes the next free `index.html.1`,
    /// as a plain download does beside an existing file. It cannot tell whose
    /// an existing numbered file is, so it leaves that alone.
    pub fn new(job: &Job, url: &Url, suffix: &str) -> Result<Self> {
        let opt = job.opt;
        let mut target = Self {
            dirs: opt.folders(url),
            name: opt.file_name(url),
            suffix: suffix.into(),
            spare: !suffix.is_empty(),
            single: opt.output.is_some(),
            offset: opt.start.unwrap_or(0),
            lead: opt.start.unwrap_or(0),
            ..Self::default()
        };
        if let Some(name) = &opt.output {
            target.onward = name == "-";
            target.name = name.clone();
            if let Some(file) = &job.output {
                let about = file.metadata()?;
                target.onward = !about.is_file() && !about.file_type().is_block_device();
                if opt.resume && about.is_file() {
                    target.offset = about.len();
                } else if !target.onward {
                    target.start = (&*file).stream_position()?;
                }
            } else if target.onward {
                target.stdout = Some(io::stdout().as_fd().try_clone_to_owned()?.into());
            }
            return Ok(target);
        }
        target.look(job, url)?;
        Ok(target)
    }
    /// A file of this program, which -O does not take.
    pub fn apart(job: &Job, url: &Url, name: OsString) -> Result<Self> {
        let mut target = Self {
            dirs: job.opt.folders(url),
            name,
            fixed: true,
            ..Self::default()
        };
        target.look(job, url)?;
        target.offset = 0;
        target.modified = None;
        Ok(target)
    }
    /// Find what is there, without changing it.
    fn look(&mut self, job: &Job, url: &Url) -> Result<()> {
        let opt = job.opt;
        let mut parent = None;
        if let Some(prefix) = &opt.prefix {
            let Ok(file) = File::open(prefix) else {
                return Ok(());
            };
            parent = Some(file);
        }
        for dir in &self.dirs {
            let Ok(file) = entry(&parent, dir).open_component(false) else {
                return Ok(());
            };
            parent = Some(file);
        }
        self.parent = parent;
        self.ready = true;
        if opt.adjust && !url.scheme.is_ftp() && !self.exists() {
            // An earlier run learned the type of the file.
            for suffix in [".html", ".css"] {
                let mut name = self.name.clone();
                name.push(suffix);
                if entry(&self.parent, &name).status().is_ok() {
                    self.name = name;
                    self.added = true;
                    break;
                }
            }
        }
        // What is wrong with the name comes up when there is a file for it.
        let _ = self.locate(job, url);
        Ok(())
    }
    /// Find the file that the download continues, compares, or replaces.
    fn locate(&mut self, job: &Job, url: &Url) -> Result<()> {
        let opt = job.opt;
        let shares = opt.walks() && opt.tree() && !url.scheme.is_ftp();
        let numbers = !opt.replaces() && !opt.no_clobber && opt.backups == 0;
        if !self.suffix.is_empty() && numbers && self.exists() {
            // The number comes before the suffix.
            self.name = self.free(&self.name)?;
        }
        // A file that does not stay is not what a local one of that name is.
        while (opt.replaces() || self.fixed) && self.suffix.is_empty() {
            match entry(&self.parent, &self.name).open_write_nofollow() {
                Ok(file) => {
                    let meta = file.metadata()?;
                    if !meta.is_file() {
                        return Err(io::Error::other(tr!("Not a regular file")));
                    }
                    if meta.nlink() != 1 && !opt.unlink {
                        // Its links count too, so it has to be open to read.
                        let own = entry(&self.parent, &self.name).open_read_nofollow();
                        self.compare(opt, own.ok())?;
                        return Err(io::Error::other(tr!("The file has other names too, and only --unlink replaces it")));
                    }
                    if !shares || !job.kept.holds(&file, self.nested)? {
                        self.file = Some(file);
                        break;
                    }
                    self.name = self.free(&self.name.clone())?;
                    self.nested = true;
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => break,
                // The link goes, and not what it leads to.
                Err(_) if opt.unlink && self.linked() => break,
                Err(e) if shares && e.kind() == io::ErrorKind::IsADirectory => {
                    let name = std::mem::replace(&mut self.name, "index.html".into());
                    self.parent = Some(entry(&self.parent, &name).open_component(false)?);
                    self.dirs.push(name);
                    self.nested = true;
                }
                Err(_) if self.linked() => {
                    if folder(&self.parent, &self.name) {
                        return Err(io::Error::from_raw_os_error(EISDIR));
                    }
                    let own = entry(&self.parent, &self.name).open_read(true, false);
                    self.compare(opt, own.ok())?;
                    if !url.scheme.is_ftp() {
                        return Err(barred());
                    }
                    // A file of an FTP server takes the place of the link.
                    self.offset = self.lead;
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        self.compare(opt, None)
    }
    /// Learn what -N and -c want to know about the file that is here. `foreign` is one
    /// that must not change.
    fn compare(&mut self, opt: &Options, foreign: Option<File>) -> Result<()> {
        self.foreign = foreign.filter(|file| file.metadata().is_ok_and(|about| about.is_file()));
        if let Some(file) = self.file.as_ref().or(self.foreign.as_ref()) {
            if opt.resume {
                self.offset = file.metadata()?.len()
            }
            if opt.timestamp {
                // -k changed the file later than the server did, so the time is that
                // of the original. If several files can be that, the server sends the
                // page again, as the time of a wrong one could hide a change.
                let original = self.original(opt);
                self.modified = match self.originals(opt).len() {
                    _ if web::converted(opt, self) => None,
                    0 | 1 => Some(original.as_ref().unwrap_or(file).metadata()?.modified()?),
                    _ => None,
                }
            }
        }
        Ok(())
    }
    /// The first name with a number that no file has.
    fn free(&self, name: &OsStr) -> Result<OsString> {
        for index in 1u64.. {
            let name = numbered(name, index);
            match entry(&self.parent, &name).status() {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(name),
                Err(e) => return Err(e),
            }
        }
        unreachable!("a directory has fewer files than there are numbers")
    }
    /// The name that the file will get, as the messages have it.
    pub fn planned(&self, opt: &Options) -> Name {
        if !self.single && self.ready && self.file.is_none() && !opt.replaces() {
            if self.exists() && opt.backups == 0 {
                if let Ok(name) = self.free(&self.whole()) {
                    return opt.placed(&self.dirs, &name);
                }
            }
        }
        self.shown(opt)
    }
    fn whole(&self) -> OsString {
        let mut name = self.name.clone();
        name.push(&self.suffix);
        name
    }
    pub fn shown(&self, opt: &Options) -> Name {
        match self.single {
            true => opt.shown(&[], &self.name),
            false => {
                let name = self.alias.clone().unwrap_or_else(|| self.whole());
                opt.placed(&self.dirs, &name)
            }
        }
    }
    /// Take the name that a reply gives the file.
    pub fn rename(&mut self, job: &Job, url: &Url, name: OsString) {
        if self.single || name == self.name {
            return;
        }
        self.name = name;
        self.file = None;
        self.foreign = None;
        self.modified = None;
        self.offset = self.lead;
        if self.ready {
            let _ = self.locate(job, url);
        }
    }
    /// Whether the name is that of a symbolic link.
    fn linked(&self) -> bool {
        let about = entry(&self.parent, &self.name).status();
        self.ready && about.is_ok_and(|about| about.is_symlink())
    }
    /// Whether there is a file here that -N can compare with.
    pub fn compares(&self) -> bool {
        self.file.is_some() || self.foreign.is_some()
    }
    /// Whether there is a file of this name. A directory is none.
    pub fn exists(&self) -> bool {
        self.ready
            && entry(&self.parent, &self.name).status().is_ok()
            && !folder(&self.parent, &self.name)
    }
    /// The file, to read it.
    pub fn read(&self) -> Result<File> {
        if !self.ready {
            return Err(io::ErrorKind::NotFound.into());
        }
        if let Some(file) = &self.foreign {
            // An earlier reader left it at another place.
            let mut file = file.try_clone()?;
            file.rewind()?;
            return Ok(file);
        }
        let file = entry(&self.parent, &self.whole()).open_read_nofollow()?;
        if let Some(saved) = &self.file {
            if identity(&file)? != identity(saved)? {
                return Err(io::Error::other(tr!("local file changed")));
            }
        }
        Ok(file)
    }
    /// The text that a download saved. With -O it begins where the file does in
    /// the output, and one that takes nothing back has none. Another file of the
    /// same name is not it, as that of -O with --spider, which saves nothing there.
    pub fn text(&self, job: &Job) -> Result<Vec<u8>> {
        let opt = job.opt;
        let mut text = Vec::new();
        if self.onward {
            return Ok(text);
        }
        let own = match self.single {
            true => job.output.is_some(),
            false => self.written || self.file.is_some(),
        };
        if !own && (!opt.no_clobber || opt.checks()) {
            return Err(io::Error::from_raw_os_error(ENOENT));
        }
        let mut file = match &opt.output {
            Some(name) => File::open(name)?,
            None => self.read()?,
        };
        file.seek(SeekFrom::Start(self.start + self.header.unwrap_or(0)))?;
        file.read_to_end(&mut text)?;
        Ok(text)
    }
    /// Remove what this run wrote.
    pub fn remove(&self) -> Result<()> {
        if !self.ready || !self.written {
            return Err(io::Error::from_raw_os_error(ENOENT));
        }
        entry(&self.parent, &self.whole()).remove(false)
    }
    fn originals(&self, opt: &Options) -> Vec<OsString> {
        let kept = || originals(&opt.listing, &self.parent, &self.name, self.added).0;
        opt.backup.then(kept).unwrap_or_default()
    }
    /// The file as it came, if -k -K changed it. -k writes the page after that, so
    /// a newer file is something else.
    pub fn original(&self, opt: &Options) -> Option<File> {
        let time = |file: &File| file.metadata()?.modified();
        let names = self.originals(opt);
        let file = entry(&self.parent, names.last()?)
            .open_read_nofollow()
            .ok()?;
        let page = entry(&self.parent, &self.name).open_read_nofollow().ok()?;
        (!self.written && time(&file).ok()? <= time(&page).ok()?).then_some(file)
    }
    /// The size to compare with the server's.
    pub fn size(&self, opt: &Options) -> Option<u64> {
        let original = self.original(opt);
        let own = self.file.as_ref().or(self.foreign.as_ref());
        let file = original.as_ref().or(own)?;
        Some(file.metadata().ok()?.len())
    }
    /// Whether another try can ask for the rest. What was a list or compressed
    /// comes whole again, which only a file can start over with.
    pub fn stuck(&self, whole: bool) -> bool {
        whole && self.taken.size > 0
    }
    /// Get ready for another try after a transfer that failed.
    pub fn again(&mut self, job: &Job, whole: bool) -> Result<()> {
        if !self.written {
            return Ok(());
        }
        self.modified = None;
        if self.onward {
            self.offset = self.lead + self.taken.size;
            return Ok(());
        }
        let output = job.output.as_ref().filter(|_| self.single);
        let Some(file) = output.or(self.file.as_ref()) else {
            return Ok(());
        };
        let about = file.metadata()?;
        // A block device has no length to continue from.
        self.offset = if whole || !about.is_file() {
            self.lead
        } else {
            (about.len() + self.lead).saturating_sub(self.start + self.header.unwrap_or(0))
        };
        Ok(())
    }
    /// Whether the output has bytes of this run that a reply goes on with, or that an
    /// output without a way back has to get again. `part` says that the reply is the
    /// rest of a file. What an earlier run left here has no version.
    fn goes_on(&self, part: bool) -> bool {
        match self.onward {
            true => self.taken.size > 0,
            false => part && self.written,
        }
    }
    /// Check a reply that brings bytes, or says that there are no more: it must be about
    /// the version that the output has a part of. What it says about the file is kept
    /// only with the first byte that the output takes, by `Noted`. So a reply that breaks
    /// off before that changes nothing, and neither does one for a file that starts over
    /// and then does not come.
    pub fn same(&mut self, size: Option<u64>, marks: [Option<&[u8]>; 2], part: bool) -> Result<()> {
        let goes_on = self.goes_on(part);
        if self.onward && goes_on && size.is_some_and(|n| n < self.lead + self.taken.size) {
            return Err(changed());
        }
        let size = size.map(|n| n.to_string().into_bytes());
        self.coming = [marks[0].map(Vec::from), marks[1].map(Vec::from), size];
        let mut pairs = self.version.iter().zip(&self.coming);
        if goes_on && pairs.any(|(old, new)| old.is_some() && new.is_some() && old != new) {
            return Err(changed());
        }
        Ok(())
    }
    /// The size of the whole file that the output has a part of, if a reply told it.
    fn whole_size(&self) -> Option<u64> {
        let size = self.version[2].as_deref().or(self.coming[2].as_deref())?;
        std::str::from_utf8(size).ok()?.parse().ok()
    }
    /// Make the directories.
    pub fn enter(&mut self, job: &mut Job<'_>, url: &Url) -> Result<()> {
        let opt = job.opt;
        let fail = |depth: usize, e: io::Error| {
            let (dirs, name) = match depth {
                0 => (&[][..], OsStr::new("")),
                _ => (&self.dirs[..depth - 1], &*self.dirs[depth - 1]),
            };
            let place = opt.placed(dirs, name).to_string();
            let place = seen(place.trim_end_matches('/'));
            opt.note(text!("%s: %s\n", place, bu_diag::reason(&e)));
            e
        };
        if !self.ready {
            let mut parent = None;
            if let Some(prefix) = &opt.prefix {
                std::fs::create_dir_all(prefix).map_err(|e| fail(0, e))?;
                parent = Some(File::open(prefix)?);
            }
            for (index, name) in self.dirs.iter().enumerate() {
                let dir = entry(&parent, name);
                if let Err(e) = dir.create_directory(0o777) {
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(fail(index + 1, e));
                    }
                }
                let mut opened = dir.open_component(false);
                let file = |e: &io::Error| e.kind() == io::ErrorKind::NotADirectory;
                if opt.walks() && !url.scheme.is_ftp() && opened.as_ref().is_err_and(file) {
                    let moved = job.kept.make_room(&parent, name);
                    opened = moved.and_then(|()| dir.open_component(false));
                }
                parent = Some(opened.map_err(|e| fail(index + 1, e))?);
            }
            self.parent = parent;
            self.ready = true;
        }
        Ok(())
    }
    /// Make the directories and the file. An older file makes room for it, for
    /// --unlink and --backups, unless the reply goes on with that one.
    fn make(&mut self, job: &mut Job<'_>, url: &Url, append: bool) -> Result<()> {
        let opt = job.opt;
        let unlink = opt.unlink || url.scheme.is_ftp() && self.linked();
        let stays = append && opt.resume || self.written || opt.backups == 0 && !unlink;
        // Older files get the numbers for --backups, and this one gets none.
        let certain = opt.replaces() || self.fixed || opt.backups > 0;
        let certain = certain && self.suffix.is_empty();
        let own = |target: &Self| match certain && opt.in_the_way(&target.dirs, &target.name) {
            true => Err(io::Error::other(tr!("This run writes a file of its own there"))),
            false => Ok(()),
        };
        if self.ready && self.file.is_some() && stays {
            // What this run began to write had its turn.
            return if self.written { Ok(()) } else { own(self) };
        }
        self.enter(job, url)?;
        if self.file.is_none() {
            self.locate(job, url)?;
        }
        own(self)?;
        if !stays && self.suffix.is_empty() {
            let replaces = opt.replaces() || self.fixed;
            let old = self.file.take().is_some() || replaces && self.linked();
            if unlink && opt.backups == 0 && old {
                entry(&self.parent, &self.name).remove(false)?;
            }
        }
        if self.file.is_some() {
            return Ok(());
        }
        let name = self.whole();
        let temporary = !self.suffix.is_empty();
        if opt.backups > 0 && !temporary {
            self.rotate(job, &name, opt.backups.into())?;
        }
        let mode = if temporary { 0o600 } else { 0o666 };
        for index in 0.. {
            let own = numbered(&name, index);
            if !certain && opt.in_the_way(&self.dirs, &own) {
                continue;
            }
            match entry(&self.parent, &own).create_new(mode) {
                Ok(file) => {
                    self.file = Some(file);
                    self.alias = (self.brief && !self.exists()).then(|| self.name.clone());
                    self.name = own;
                    self.suffix.clear();
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if folder(&self.parent, &own) {
                        if !temporary {
                            self.name = own;
                        }
                        return Err(io::Error::from_raw_os_error(EISDIR));
                    }
                    if (opt.replaces() || self.fixed) && !temporary {
                        return Err(e);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    /// Make a symbolic link of this name, for --no-retr-symlinks. Nothing that this
    /// program writes goes through one.
    pub fn link(&mut self, job: &mut Job<'_>, url: &Url, to: &[u8]) -> Result<()> {
        let opt = job.opt;
        let quoted = |name: &OsStr| bu_quote::marked(name);
        if opt.checks() || opt.delete || to.is_empty() {
            let name = quoted(self.shown(opt).as_ref());
            opt.say(tr!("Skipping symlink %s.\n", name));
            return Ok(());
        }
        if opt.no_clobber && self.exists() {
            let name = quoted(self.shown(opt).as_ref());
            opt.say(tr!("File %s already there; not retrieving.\n", name));
            return Ok(());
        }
        self.file = None;
        self.foreign = None;
        self.enter(job, url)?;
        let to = OsStr::from_bytes(to);
        let old = entry(&self.parent, &self.name).status();
        let old = old.ok().map(|about| about.is_symlink());
        let same = old == Some(true) && {
            let own = entry(&self.parent, &self.name).read_link(to.len() + 1)?;
            own == to.as_bytes()
        };
        let rotates = old.is_some() && !same && opt.backups > 0;
        if old.is_some() && !same && !rotates && !opt.replaces() {
            self.name = self.free(&self.name)?;
        }
        if !same && opt.in_the_way(&self.dirs, &self.name) {
            let name = opt.placed(&self.dirs, &self.name);
            opt.note(tr!("%s: no link takes the place of a file that this run writes\n\n", name));
            return Err(told(3));
        }
        let name = quoted(opt.placed(&self.dirs, &self.name).as_ref());
        if same {
            opt.say(tr!("Already have correct symlink %s -> %s\n\n", name, quoted(to)));
            return Ok(());
        }
        opt.say(tr!("Creating symlink %s -> %s\n", name, quoted(to)));
        let place = entry(&self.parent, &self.name);
        let made = if rotates {
            let moved = self.rotate(job, &self.name, opt.backups.into());
            moved.and_then(|()| place.symlink(to))
        } else if old.is_some() && opt.replaces() {
            // The old file stays until there is a link to take its place.
            let free = self.free(&self.name)?;
            let next = entry(&self.parent, &free);
            next.symlink(to).and_then(|()| {
                let moved = next.rename(&place);
                moved.inspect_err(|_| drop(next.remove(false)))
            })
        } else {
            place.symlink(to)
        };
        made.map_err(|error| {
            opt.note(text!("symlink: %s\n\n", bu_diag::reason(&error)));
            told(3)
        })?;
        opt.say(format_args!("\n"));
        job.saved.replaced(opt, &self.dirs, &self.name);
        Ok(())
    }
    /// Move the file with this name, and those with a number after it, one
    /// number up. When a directory or a file that this run writes itself would have to
    /// move or to make room, nothing does.
    fn rotate(&self, job: &mut Job<'_>, name: &OsStr, count: u64) -> Result<()> {
        let there = |index| {
            let name = numbered(name, index);
            entry(&self.parent, &name).status().is_ok()
        };
        let folder = |index| folder(&self.parent, &numbered(name, index));
        if (0..count).any(|index| there(index) && (folder(index) || folder(index + 1))) {
            return Err(io::Error::from_raw_os_error(EISDIR));
        }
        let own = |index| job.opt.in_the_way(&self.dirs, &numbered(name, index));
        if (0..count).any(|index| there(index) && (own(index) || own(index + 1))) {
            return Err(io::Error::other(tr!("This run writes to a file with the name of a backup")));
        }
        for index in (0..count).rev() {
            let (old, new) = (numbered(name, index), numbered(name, index + 1));
            match entry(&self.parent, &old).rename(&entry(&self.parent, &new)) {
                Ok(()) => job.saved.replaced(job.opt, &self.dirs, &new),
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                Err(_) => {}
            }
        }
        Ok(())
    }
    /// Get the file ready, from `offset` on if `append` is set. An error is
    /// told here.
    pub fn open(&mut self, job: &mut Job<'_>, url: &Url, append: bool) -> Result<()> {
        let result = self.begin(job, url, append);
        result.map_err(|e| self.unwritable(job.opt, &e))
    }
    /// The same, for a caller that has the last word about an error.
    pub fn begin(&mut self, job: &mut Job<'_>, url: &Url, append: bool) -> Result<()> {
        let opt = job.opt;
        self.prepare(job, url, append).inspect_err(|e| {
            let (name, reason) = (self.shown(opt), bu_diag::reason(e));
            opt.note(text!("%s: %s\n", name, reason));
        })
    }
    /// Say that a write failed.
    pub fn unwritable(&self, opt: &Options, error: &io::Error) -> io::Error {
        let name = bu_quote::marked(self.shown(opt));
        opt.say(format_args!("\n"));
        if error.kind() == io::ErrorKind::InvalidData {
            // The server is at fault, not the output.
            opt.note(text!("wget: %s\n", bu_diag::reason(error)));
            return told(4);
        }
        opt.note(tr!("Cannot write to %s (%s).\n", name, bu_diag::reason(error)));
        told(3)
    }
    fn prepare(&mut self, job: &mut Job<'_>, url: &Url, append: bool) -> Result<()> {
        if !self.single {
            self.make(job, url, append)?;
            job.saved.replaced(job.opt, &self.dirs, &self.name);
        }
        if !self.goes_on(append) {
            // The output loses the bytes that this was about.
            self.version = Version::default();
        }
        let first = !std::mem::replace(&mut self.written, true);
        if self.onward {
            return Ok(());
        }
        let output = job.output.as_ref().filter(|_| self.single);
        let Some(mut file) = output.or(self.file.as_ref()) else {
            return Ok(());
        };
        let regular = file.metadata()?.is_file();
        let place = match append {
            true => self.start + self.header.unwrap_or(0) + self.offset - self.lead,
            false => self.start,
        };
        // The first part for --start-pos goes on with nothing that is here.
        if append && regular && (!first || job.opt.resume) {
            if file.seek(SeekFrom::End(0))? != place {
                return Err(io::Error::other(tr!("partial file changed during transfer")));
            }
        } else if regular {
            file.set_len(place)?;
        }
        file.seek(SeekFrom::Start(place))?;
        Ok(())
    }
    /// Write the header that --save-headers wants before the file. It is not a
    /// part of the file, so no request counts it, and an output that takes
    /// nothing back gets one only.
    pub fn preface(&mut self, output: Option<&File>, header: &[u8]) -> Result<()> {
        if self.onward && self.header.is_some() {
            return Ok(());
        }
        self.header = Some(header.len() as u64);
        let output = output.filter(|_| self.single).or(self.stdout.as_ref());
        match output.or(self.file.as_ref()) {
            Some(mut file) => file.write_all(header),
            None => Ok(()),
        }
    }
    /// Where the bytes of the file go. `append` is that of `open`.
    pub fn writer<'a>(&'a mut self, job: &'a Job<'_>, append: bool) -> Box<dyn Write + 'a> {
        self.writer_to(job.output.as_ref(), append)
    }
    /// The same, with the output of -O.
    pub fn writer_to<'a>(
        &'a mut self,
        output: Option<&'a File>,
        append: bool,
    ) -> Box<dyn Write + 'a> {
        let output = output.filter(|_| self.single);
        let lead = if append { 0 } else { self.lead };
        if self.onward {
            let again = !append && self.taken.size > 0;
            // The first reply can have told a size, where this one did not.
            let size = self.whole_size().filter(|_| again);
            let (version, coming) = (&mut self.version, &mut self.coming);
            let onward = Onward {
                out: match output.or(self.stdout.as_ref()) {
                    Some(out) => Box::new(Noted {
                        out,
                        version,
                        coming,
                    }),
                    None => Box::new(io::sink()),
                },
                taken: &mut self.taken,
                again: again.then(Taken::default),
                whole: size.map(|size| size.saturating_sub(self.lead)),
            };
            return Box::new(Later(onward, lead));
        }
        let (version, coming) = (&mut self.version, &mut self.coming);
        match output.or(self.file.as_ref()) {
            Some(out) => Box::new(Later(
                Noted {
                    out,
                    version,
                    coming,
                },
                lead,
            )),
            None => Box::new(io::sink()),
        }
    }
    /// The file that has what came, or that of -O.
    fn filled<'a>(&'a self, job: &'a Job) -> Option<&'a File> {
        let output = job.output.as_ref().filter(|_| self.single);
        output.or(self.file.as_ref())
    }
    /// Give the file the permissions that it has on the server.
    pub fn permit(&self, job: &Job, mode: u32) -> Result<()> {
        match self.filled(job) {
            Some(file) if file.metadata()?.is_file() => {
                file.set_permissions(std::fs::Permissions::from_mode(mode))
            }
            _ => Ok(()),
        }
    }
    /// --xattr: write where the file came from into its attributes, with the
    /// URL that led there if it is another one.
    pub fn describe(&self, job: &Job, url: &Url, start: Option<String>) {
        let Some(file) = self.filled(job) else {
            return;
        };
        let mut last = url.clone();
        last.login = None;
        let facts = [
            ("user.xdg.origin.url", Some(show(&last))),
            ("user.xdg.referrer.url", start),
        ];
        for (name, value) in facts {
            let Some(value) = value else { continue };
            // Not every file system has them, and that is no news.
            let _ = set_attribute(file, name.as_bytes(), value.as_bytes());
        }
    }
    /// Give the file the time that the server has for it. Only its owner can, and
    /// the file is complete without it.
    pub fn stamp(&self, job: &Job, time: Option<SystemTime>) {
        let file = self.filled(job);
        let (Some(file), Some(time)) = (file, time.filter(|_| !job.opt.no_times)) else {
            return;
        };
        let set = |file: &File| match file.metadata()?.is_file() {
            true => file.set_modified(time),
            false => Ok(()),
        };
        if let Err(error) = set(file) {
            let (name, reason) = (self.shown(job.opt), bu_diag::reason(&error));
            job.opt.note(text!("utime(%s): %s\n", name, reason));
        }
    }
}
