//! What a request sends: bytes, or a large file, which stays where it is until
//! its bytes go out. Several requests can send one body.
use super::{message, Error, Result};
use std::{
    borrow::Cow,
    fmt,
    fs::{File, Metadata},
    io::{self, Read},
    os::unix::fs::FileExt,
    sync::Arc,
};

/// The most bytes to take from a file at once.
const PIECE: usize = 1 << 16;
/// A file with fewer bytes than this is read at once.
const LARGE: u64 = 1 << 20;

/// Some of the bytes, or all of them.
#[derive(Clone)]
pub(crate) struct Body {
    source: Source,
    start: u64,
    size: u64,
}
#[derive(Clone)]
enum Source {
    Held(Arc<Vec<u8>>),
    File(Arc<File>),
}
impl From<Vec<u8>> for Body {
    fn from(bytes: Vec<u8>) -> Self {
        let size = bytes.len() as u64;
        Self {
            source: Source::Held(Arc::new(bytes)),
            start: 0,
            size,
        }
    }
}
impl Body {
    /// All that a file has now.
    pub(crate) fn of(mut file: File) -> io::Result<Self> {
        let meta = file.metadata()?;
        if meta.is_file() && meta.len() >= LARGE {
            return Ok(Self {
                source: Source::File(Arc::new(file)),
                start: 0,
                size: meta.len(),
            });
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes.into())
    }
    pub(crate) fn len(&self) -> u64 {
        self.size
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.size == 0
    }
    /// What follows this many bytes.
    pub(crate) fn after(&self, count: u64) -> Self {
        let count = count.min(self.size);
        Self {
            source: self.source.clone(),
            start: self.start + count,
            size: self.size - count,
        }
    }
    /// Whether the bytes are in a file.
    pub(crate) fn lies(&self) -> bool {
        matches!(self.source, Source::File(_))
    }
    /// The file that has the bytes, unless they are in memory.
    pub(crate) fn place(&self) -> Option<Metadata> {
        match &self.source {
            Source::Held(_) => None,
            Source::File(file) => file.metadata().ok(),
        }
    }
    /// All of the bytes, in memory.
    pub(crate) fn whole(&self) -> Result<Cow<'_, [u8]>> {
        let file = match &self.source {
            Source::Held(bytes) => return Ok(Cow::Borrowed(&bytes[self.start as usize..])),
            Source::File(file) => file,
        };
        let mut all = vec![0; usize::try_from(self.size).map_err(|_| super::BAD)?];
        let mut got = 0;
        while got < all.len() {
            let some = self.take(file, got as u64, &mut all[got..]);
            got += some.map_err(|error| short(&error).unwrap_or(super::BAD))?;
        }
        Ok(Cow::Owned(all))
    }
    /// Up to `most` of the bytes from this place on, and none only at the end.
    /// `room` takes those of a file.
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
            Source::File(file) => {
                room.resize(left.min(PIECE), 0);
                if left > 0 {
                    let got = self.take(file, at, room)?;
                    room.truncate(got);
                }
                Ok(room)
            }
        }
    }
    /// Read some of the bytes of the file.
    fn take(&self, file: &File, at: u64, room: &mut [u8]) -> io::Result<usize> {
        loop {
            match file.read_at(room, self.start + at) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Ok(count @ 1..) => return Ok(count),
                // The file lost them since the transfer began.
                Ok(0) | Err(_) => {
                    let size = self.size;
                    return Err(io::Error::other(Short { got: at, size }));
                }
            }
        }
    }
}

/// The place of a request in its body.
pub(crate) struct Cursor {
    body: Body,
    at: u64,
    /// The bytes that came last from a file, and how many of them went out.
    room: Vec<u8>,
    used: usize,
}
impl Cursor {
    pub(crate) fn new(body: Body) -> Self {
        Self {
            body,
            at: 0,
            room: Vec::new(),
            used: 0,
        }
    }
    pub(crate) fn left(&self) -> u64 {
        self.body.size - self.at
    }
    pub(crate) fn over(&self) -> bool {
        self.left() == 0
    }
    /// The next bytes, and none only at the end.
    pub(crate) fn next(&mut self) -> io::Result<&[u8]> {
        if !self.body.lies() {
            return self.body.piece(self.at, usize::MAX, &mut self.room);
        }
        if self.used == self.room.len() {
            self.body.piece(self.at, PIECE, &mut self.room)?;
            self.used = 0;
        }
        Ok(&self.room[self.used..])
    }
    pub(crate) fn consume(&mut self, count: usize) {
        self.at += count as u64;
        self.used += if self.body.lies() { count } else { 0 };
    }
}

/// A file has fewer bytes than it had when the transfer began.
#[derive(Debug)]
struct Short {
    got: u64,
    size: u64,
}
impl fmt::Display for Short {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let Self { got, size } = self;
        write!(
            f,
            "client read function EOF fail, only {got}/{size} of needed bytes read"
        )
    }
}
impl std::error::Error for Short {}
/// The error of a transfer whose file lost some of its bytes.
pub(crate) fn short(error: &io::Error) -> Option<Error> {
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
    for (body, bytes) in [
        (body.clone(), &bytes[..]),
        (body.after(70_000), &bytes[70_000..]),
    ] {
        let mut cursor = Cursor::new(body);
        let mut out: Vec<u8> = Vec::new();
        while !cursor.over() {
            let piece = cursor.next().unwrap();
            let count = piece.len().min(40_000);
            out.extend(&piece[..count]);
            cursor.consume(count);
        }
        assert!(out == bytes);
        assert!(cursor.next().unwrap().is_empty());
    }
    assert!(body.after(u64::MAX).is_empty());
    // What is still there goes out, and then the transfer ends.
    let file = File::options().write(true).open(&path).unwrap();
    file.set_len(1000).unwrap();
    std::fs::remove_file(&path).unwrap();
    let mut room = Vec::new();
    assert_eq!(body.piece(0, PIECE, &mut room).unwrap(), &bytes[..1000]);
    let error = body.piece(1000, PIECE, &mut room).unwrap_err();
    assert_eq!(short(&error).map(|error| error.0), Some(26));
    assert_eq!(body.whole().map_err(|error| error.0), Err(26));
}
