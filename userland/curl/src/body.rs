//! What a request sends: bytes, a large file, which stays where it is until its
//! bytes go out, or what comes from standard input meanwhile. Several requests
//! can send one body.
use super::{
    flow::{self, Flow},
    message,
    transfer::held,
    Error, Result,
};
use std::{
    borrow::Cow,
    ffi::OsStr,
    fmt,
    fs::{File, Metadata},
    io::{self, Read, Write},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

/// How much of a file goes out at once, or twice that where there is room.
pub(crate) const PIECE: usize = 1 << 16;
/// A file with fewer bytes than this is read at once.
const LARGE: u64 = 1 << 20;

/// Some of the bytes, or all of them.
#[derive(Clone)]
pub(crate) struct Body {
    source: Source,
    start: u64,
    /// `ENDLESS` until the end of a flow.
    size: u64,
}
/// The size of a body that no one knows before its end.
const ENDLESS: u64 = u64::MAX;
#[derive(Clone)]
enum Source {
    Held(Arc<Vec<u8>>),
    File(Arc<Large>),
    /// One after the other.
    Parts(Arc<Vec<Body>>),
    Flow(Flow),
}

/// The device and the number of a file, which all of its names have in common.
pub(crate) type Place = (u64, u64);
pub(crate) fn place(file: &Metadata) -> Place {
    (file.dev(), file.ino())
}
/// A file that stays where it is.
struct Large {
    file: Mutex<Option<Arc<File>>>,
    /// Where to open it again. It is closed then unless its bytes are on their
    /// way, as a form can have more files than a process may open.
    path: Option<PathBuf>,
    place: Place,
    size: u64,
    /// The bytes, once an output takes the place of the file.
    saved: OnceLock<Saved>,
}
/// Bytes that lost their file.
pub(crate) enum Saved {
    Held(Vec<u8>),
    /// A file without a name.
    Aside(File),
}
impl Saved {
    /// Take the bytes of a file from a place on. Many go into a file of their own, next to
    /// `path`: a system can have its folder for such files in memory. If there is no room for it,
    /// they are held after all.
    pub(crate) fn new(file: &File, from: u64, size: u64, path: &Path) -> io::Result<Self> {
        if size >= LARGE {
            if let Ok(aside) = aside(file, from, size, path) {
                return Ok(Self::Aside(aside));
            }
        }
        load(file, from, size).map(Self::Held)
    }
    /// Copy some of the bytes. None are left at the end.
    pub(crate) fn read(&self, at: u64, room: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Held(bytes) => bytes.get(at as usize..).unwrap_or_default().read(room),
            Self::Aside(file) => read_at(file, at, room),
        }
    }
}
/// A copy of some of a file, which is gone when the program ends.
fn aside(file: &File, mut from: u64, size: u64, path: &Path) -> io::Result<File> {
    let mut word = [0; 8];
    bu_sys::random_bytes(&mut word)?;
    let name = path.with_file_name(format!(".{:016x}.tmp", u64::from_ne_bytes(word)));
    let mut how = File::options();
    how.read(true).write(true).create_new(true).mode(0o600);
    let mut copy = how.open(&name)?;
    std::fs::remove_file(name)?;
    let mut room = vec![0; 4 * PIECE];
    let end = from + size;
    while from < end {
        let most = room.len().min((end - from) as usize);
        match read_at(file, from, &mut room[..most])? {
            0 => break,
            count => {
                copy.write_all(&room[..count])?;
                from += count as u64;
            }
        }
    }
    Ok(copy)
}
/// All of them, for `save`.
static FILES: Mutex<Vec<Weak<Large>>> = Mutex::new(Vec::new());
/// Keep the bytes of a file that is about to lose them, if some request still sends them.
pub(crate) fn save(path: &Path, file: &Metadata) -> io::Result<()> {
    let mut all = held(&FILES);
    all.retain(|own| own.strong_count() > 0);
    let own = all.iter().filter_map(Weak::upgrade);
    for own in own.filter(|own| own.place == place(file) && own.saved.get().is_none()) {
        let saved = Saved::new(&*own.open()?, 0, own.size, path)?;
        own.close();
        let _ = own.saved.set(saved);
    }
    flow::save(path, file)
}
/// This many bytes of a file from a place on, or those that it has.
fn load(file: &File, from: u64, size: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let size = usize::try_from(size).map_err(|_| io::ErrorKind::OutOfMemory)?;
    bytes.try_reserve_exact(size)?;
    bytes.resize(size, 0);
    let mut got = 0;
    while got < size {
        match read_at(file, from + got as u64, &mut bytes[got..])? {
            0 => break,
            count => got += count,
        }
    }
    bytes.truncate(got);
    Ok(bytes)
}
fn read_at(file: &File, at: u64, room: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read_at(room, at) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            done => return done,
        }
    }
}
impl Large {
    fn new(file: File, meta: &Metadata, path: Option<PathBuf>) -> Arc<Self> {
        let own = Arc::new(Self {
            file: Mutex::new(path.is_none().then(|| file.into())),
            path,
            place: place(meta),
            size: meta.len(),
            saved: OnceLock::new(),
        });
        let mut all = held(&FILES);
        all.retain(|other| other.strong_count() > 0);
        all.push(Arc::downgrade(&own));
        own
    }
    fn open(&self) -> io::Result<Arc<File>> {
        let mut own = held(&self.file);
        if let Some(file) = &*own {
            return Ok(file.clone());
        }
        let file = File::open(self.path.as_deref().ok_or(io::ErrorKind::NotFound)?)?;
        // The size that the server knows is not that of another file.
        if place(&file.metadata()?) != self.place {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(own.insert(file.into()).clone())
    }
    fn close(&self) {
        if self.path.is_some() {
            *held(&self.file) = None;
        }
    }
    /// Copy some of the bytes. None are left at the end.
    fn read(&self, at: u64, room: &mut [u8]) -> io::Result<usize> {
        let mut got = match self.saved.get() {
            Some(_) => Ok(0),
            None => self.open().and_then(|file| read_at(&file, at, room)),
        };
        // The file may have lost them since the first look.
        if let Some(saved) = self.saved.get() {
            got = saved.read(at, room);
        }
        if !matches!(got, Ok(count @ 1..) if at + (count as u64) < self.size) {
            self.close();
        }
        got
    }
}
impl Default for Body {
    fn default() -> Self {
        Vec::new().into()
    }
}
impl From<Vec<u8>> for Body {
    fn from(bytes: Vec<u8>) -> Self {
        Arc::new(bytes).into()
    }
}
impl From<Arc<Vec<u8>>> for Body {
    fn from(bytes: Arc<Vec<u8>>) -> Self {
        Self {
            size: bytes.len() as u64,
            source: Source::Held(bytes),
            start: 0,
        }
    }
}
impl Body {
    /// All that a file has now.
    pub(crate) fn of(file: File) -> io::Result<Self> {
        Self::read(file, None)
    }
    /// The same for a file that opens again when its bytes go out.
    pub(crate) fn at(path: &OsStr) -> io::Result<Self> {
        Self::read(File::open(path)?, Some(path.into()))
    }
    fn read(mut file: File, path: Option<PathBuf>) -> io::Result<Self> {
        let meta = file.metadata()?;
        if meta.is_file() && meta.len() >= LARGE {
            return Ok(Self {
                source: Source::File(Large::new(file, &meta, path)),
                start: 0,
                size: meta.len(),
            });
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes.into())
    }
    /// One after the other.
    pub(crate) fn join(parts: Vec<Body>) -> Self {
        // Those in memory can as well be one.
        if !parts.iter().any(Self::lies) {
            let held: Vec<_> = parts.iter().map(Self::held).collect();
            return held.concat().into();
        }
        Self {
            size: parts.iter().map(Self::len).sum(),
            source: Source::Parts(Arc::new(parts)),
            start: 0,
        }
    }
    /// What comes from here goes out as it does.
    pub(crate) fn flowing(flow: Flow) -> Self {
        Self {
            source: Source::Flow(flow),
            start: 0,
            size: ENDLESS,
        }
    }
    /// The source whose bytes come as they go out.
    pub(crate) fn flow(&self) -> Option<&Flow> {
        match &self.source {
            Source::Flow(flow) => Some(flow),
            _ => None,
        }
    }
    /// Get ready for a request that sends the body from its start.
    pub(crate) fn begin(&self) -> Result<()> {
        self.flow().map_or(Ok(()), Flow::begin)
    }
    /// How many bytes there are. A flow has to end before anyone knows.
    pub(crate) fn measured(&self) -> Result<u64> {
        match self.flow() {
            Some(flow) => Ok(flow.whole()?.len() as u64),
            None => Ok(self.size),
        }
    }
    /// The same, if someone knows it already.
    pub(crate) fn known(&self) -> Option<u64> {
        self.flow().map_or(Some(self.size), Flow::known)
    }
    pub(crate) fn len(&self) -> u64 {
        self.size
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.size == 0
    }
    /// What follows this many bytes.
    pub(crate) fn after(&self, count: u64) -> Self {
        if let Some(flow) = self.flow() {
            return Self::flowing(flow.after(count));
        }
        let count = count.min(self.size);
        Self {
            source: self.source.clone(),
            start: self.start + count,
            size: self.size - count,
        }
    }
    /// What follows this many bytes at a server, which has them as they went out.
    pub(crate) fn behind(&self, count: u64) -> Self {
        match self.flow() {
            Some(flow) => Self::flowing(flow.behind(count)),
            None => self.after(count),
        }
    }
    /// Whether bytes are not in memory.
    pub(crate) fn lies(&self) -> bool {
        !matches!(self.source, Source::Held(_))
    }
    /// The bytes that are in memory.
    pub(crate) fn held(&self) -> &[u8] {
        match &self.source {
            Source::Held(bytes) => &bytes[self.start as usize..],
            _ => &[],
        }
    }
    /// Whether this file has the bytes.
    pub(crate) fn within(&self, file: &Metadata) -> bool {
        match &self.source {
            Source::File(own) => own.place == place(file),
            Source::Flow(flow) => flow.within(file),
            _ => false,
        }
    }
    /// All of the bytes, in memory.
    pub(crate) fn whole(&self) -> Result<Cow<'_, [u8]>> {
        if !self.lies() {
            return Ok(Cow::Borrowed(self.held()));
        }
        if let Some(flow) = self.flow() {
            return Ok(Cow::Owned(flow.whole()?));
        }
        let mut all = vec![0; usize::try_from(self.size).map_err(|_| super::BAD)?];
        let mut got = 0;
        while got < all.len() {
            let some = self.take(got as u64, &mut all[got..]);
            got += some.map_err(|error| short(&error).unwrap_or(super::BAD))?;
        }
        Ok(Cow::Owned(all))
    }
    /// Up to `most` of the bytes from this place on, and none only at the end.
    /// `room` takes those of a file, which come in pieces.
    pub(crate) fn piece<'a>(
        &'a self,
        at: u64,
        most: usize,
        room: &'a mut Vec<u8>,
    ) -> io::Result<&'a [u8]> {
        let left = self.size.saturating_sub(at).min(most as u64) as usize;
        match &self.source {
            Source::Held(bytes) => {
                let from = (self.start + at.min(self.size)) as usize;
                Ok(&bytes[from..from + left])
            }
            _ => {
                room.resize(left.min(2 * PIECE), 0);
                if left > 0 {
                    let got = self.take(at, room)?;
                    room.truncate(got);
                }
                Ok(room)
            }
        }
    }
    /// Copy some of the bytes, as far as there is room.
    fn take(&self, at: u64, room: &mut [u8]) -> io::Result<usize> {
        let file = match &self.source {
            Source::Held(_) => return (&self.held()[at as usize..]).read(room),
            Source::File(file) => file,
            Source::Parts(parts) => return self.gather(parts, at, room),
            Source::Flow(flow) => return flow.read(at, room),
        };
        match file.read(self.start + at, room) {
            Ok(count @ 1..) => Ok(count),
            // The file lost them since the transfer began.
            Ok(0) | Err(_) => Err(io::Error::other(Short {
                got: at,
                size: self.size,
                form: false,
            })),
        }
    }
}

impl Body {
    /// Take from each part that begins before the room is full.
    fn gather(&self, parts: &[Body], at: u64, room: &mut [u8]) -> io::Result<usize> {
        let mut skip = self.start + at;
        let mut got = 0;
        for part in parts {
            if skip >= part.size {
                skip -= part.size;
                continue;
            }
            while skip < part.size && got < room.len() {
                let end = room.len().min(got + (part.size - skip) as usize);
                match part.take(skip, &mut room[got..end]) {
                    Ok(count) => {
                        got += count;
                        skip += count as u64;
                    }
                    // What came before it goes out first.
                    Err(_) if got > 0 => return Ok(got),
                    Err(error) => {
                        // As in the original, the rest of the form counts too.
                        let cut = error.get_ref().and_then(|e| e.downcast_ref::<Short>());
                        let lost = cut.map_or(0, |cut| cut.size - cut.got);
                        return Err(io::Error::other(Short {
                            got: self.size - lost,
                            size: self.size,
                            form: true,
                        }));
                    }
                }
            }
            skip = 0;
        }
        Ok(got)
    }
}

/// The place of a request in its body.
pub(crate) struct Cursor {
    body: Body,
    at: u64,
    /// The end of a flow came.
    ended: bool,
    /// The bytes that came last from a file, and how many of them went out.
    room: Vec<u8>,
    used: usize,
}
impl Cursor {
    pub(crate) fn new(body: Body) -> Self {
        Self {
            body,
            at: 0,
            ended: false,
            room: Vec::new(),
            used: 0,
        }
    }
    /// How many bytes are still to come, if anyone knows.
    pub(crate) fn left(&self) -> Option<u64> {
        Some(self.body.size - self.at).filter(|_| self.body.size != ENDLESS)
    }
    /// How many bytes were taken.
    pub(crate) fn at(&self) -> u64 {
        self.at
    }
    pub(crate) fn over(&self) -> bool {
        self.ended || self.left() == Some(0)
    }
    /// The source that has to be ready before `next` finds bytes at once.
    pub(crate) fn awaits(&self) -> Option<&Flow> {
        let empty = self.used == self.room.len() && !self.ended;
        self.body.flow().filter(|_| empty)
    }
    /// The next bytes, and none only at the end. There is room for `most`, so a
    /// file is read in parts that go out whole.
    pub(crate) fn next(&mut self, most: usize) -> io::Result<&[u8]> {
        if !self.body.lies() {
            return self.body.piece(self.at, usize::MAX, &mut self.room);
        }
        if self.used == self.room.len() {
            self.body.piece(self.at, most, &mut self.room)?;
            self.used = 0;
            self.ended = self.room.is_empty();
        }
        Ok(&self.room[self.used..])
    }
    pub(crate) fn consume(&mut self, count: usize) {
        self.at += count as u64;
        self.used += if self.body.lies() { count } else { 0 };
    }
}

impl Read for Cursor {
    fn read(&mut self, room: &mut [u8]) -> io::Result<usize> {
        let count = self.next(PIECE)?.read(room)?;
        self.consume(count);
        Ok(count)
    }
}

/// A file has fewer bytes than it had when the transfer began.
#[derive(Debug)]
struct Short {
    got: u64,
    size: u64,
    form: bool,
}
impl fmt::Display for Short {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { got, size, form } = self;
        let what = if *form { "mime read" } else { "read function" };
        write!(
            f,
            "client {what} EOF fail, only {got}/{size} of needed bytes read"
        )
    }
}
impl std::error::Error for Short {}
/// The error of a transfer whose file lost some of its bytes, or whose source
/// fails or cannot start again.
pub(crate) fn short(error: &io::Error) -> Option<Error> {
    if let Some(own) = flow::broken(error) {
        return Some(own);
    }
    let short = error.get_ref()?.downcast_ref::<Short>()?;
    Some(message(26, short.to_string()))
}

#[test]
fn files() {
    let path = std::env::temp_dir().join(format!("curl-body-{}", std::process::id()));
    let bytes: Vec<u8> = (0..LARGE + 100_000).map(|n| (n % 251) as u8).collect();
    std::fs::write(&path, &bytes).unwrap();
    let body = Body::of(File::open(&path).unwrap()).unwrap();
    assert!(body.lies());
    assert_eq!(&*body.whole().unwrap(), &bytes);
    // Another request starts again, and -C leaves bytes out.
    let text = |text: &str| Body::from(text.as_bytes().to_vec());
    let form = Body::join(vec![
        text("begin"),
        Body::join(vec![body.clone(), text("middle")]),
        body.after(70_000),
        text("end"),
    ]);
    let formed = [b"begin", &bytes[..], b"middle", &bytes[70_000..], b"end"].concat();
    assert_eq!(&*form.whole().unwrap(), &formed);
    for (body, bytes) in [
        (body.clone(), &bytes[..]),
        (body.after(70_000), &bytes[70_000..]),
        (form.clone(), &formed[..]),
        (form.after(1_200_000), &formed[1_200_000..]),
    ] {
        let mut cursor = Cursor::new(body);
        let mut out: Vec<u8> = Vec::new();
        while !cursor.over() {
            let piece = cursor.next(PIECE).unwrap();
            let count = piece.len().min(40_000);
            out.extend(&piece[..count]);
            cursor.consume(count);
        }
        assert!(out == bytes);
        assert!(cursor.next(PIECE).unwrap().is_empty());
    }
    assert!(body.after(u64::MAX).is_empty());
    // Whatever the room is, a file is never in memory as a whole.
    let mut room = Vec::new();
    assert!(form.piece(0, usize::MAX, &mut room).unwrap().len() <= 2 * PIECE);
    // The bytes that an output takes the place of are still there. A file with a
    // name is open only while its bytes are on their way.
    let named = Body::at(path.as_os_str()).unwrap();
    let open = || matches!(&named.source, Source::File(own) if held(&own.file).is_some());
    assert!(!open());
    named.piece(0, PIECE, &mut room).unwrap();
    assert!(open());
    assert_eq!(&*named.whole().unwrap(), &bytes);
    assert!(!open());
    let copy = path.with_extension("copy");
    std::fs::copy(&path, &copy).unwrap();
    for (beside, aside) in [(&*copy, true), (Path::new("/dev/null/x"), false)] {
        let own = Body::at(copy.as_os_str()).unwrap();
        let saved = Body::join(vec![text("begin"), own.clone()]);
        save(beside, &copy.metadata().unwrap()).unwrap();
        std::fs::write(&copy, "short").unwrap();
        assert_eq!(&*saved.whole().unwrap(), &formed[..5 + bytes.len()]);
        let Source::File(own) = &own.source else {
            panic!("not a large file");
        };
        assert_eq!(matches!(own.saved.get(), Some(Saved::Aside(_))), aside);
        std::fs::copy(&path, &copy).unwrap();
    }
    // Another file of that name is not the one that the request began with.
    std::fs::remove_file(&copy).unwrap();
    std::fs::copy(&path, &copy).unwrap();
    let replaced = Body::at(copy.as_os_str()).unwrap();
    std::fs::rename(&copy, copy.with_extension("old")).unwrap();
    std::fs::copy(&path, &copy).unwrap();
    assert_eq!(replaced.whole().map_err(|error| error.0), Err(26));
    std::fs::remove_file(copy.with_extension("old")).unwrap();
    std::fs::remove_file(&copy).unwrap();
    // What is still there goes out, and then the transfer ends.
    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(1000).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(body.piece(0, PIECE, &mut room).unwrap(), &bytes[..1000]);
    let error = body.piece(1000, PIECE, &mut room).unwrap_err();
    assert_eq!(short(&error).map(|error| error.0), Some(26));
    assert_eq!(form.piece(0, PIECE, &mut room).unwrap(), &formed[..1005]);
    let error = form.piece(1005, PIECE, &mut room).unwrap_err();
    assert_eq!(short(&error).map(|error| error.0), Some(26));
    assert_eq!(body.whole().map_err(|error| error.0), Err(26));
}
