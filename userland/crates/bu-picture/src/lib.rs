//! Pictures: read, made smaller, cut, turned, and written again, for a server that does so on the
//! way to a client. JPEG is that of ITU-T T.81, PNG that of the W3C, GIF the version 89a of
//! CompuServe, and WebP that of RFC 9649 with the lossy pictures of RFC 6386.
//!
//! Pictures come from strangers. The number of pixels is checked against a limit before anything
//! is made for them, and the time goes with that number and with the length of the file. Memory
//! goes with the rows that come, not with what a head says, and `need` tells how much it can be.
#![forbid(unsafe_code)]
mod change;
mod codes;
mod gif;
mod jpeg;
mod palette;
mod png;
mod reduce;
mod webp;
pub use change::{change, need, Change, Fit};

/// Red, green, blue, and how much of what is behind it a pixel hides.
pub type Pixel = [u8; 4];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Jpeg,
    Png,
    Gif,
    Webp,
}
impl Kind {
    /// What the first bytes of a file say.
    pub fn of(bytes: &[u8]) -> Option<Self> {
        // The original asks for 16 bytes too, and no picture is shorter.
        if bytes.len() < 16 {
            return None;
        }
        match bytes {
            [0xff, 0xd8, ..] => Some(Self::Jpeg),
            [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some(Self::Gif),
            [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => Some(Self::Png),
            [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some(Self::Webp),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Jpeg => "jpeg",
            Self::Png => "png",
            Self::Gif => "gif",
            Self::Webp => "webp",
        }
    }
    pub fn media_type(self) -> &'static str {
        match self {
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Gif => "image/gif",
            Self::Webp => "image/webp",
        }
    }
}

/// Why there is no picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error(pub &'static str);
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for Error {}
type Result<T, E = Error> = std::result::Result<T, E>;
const ENDS: Error = Error("the picture ends too early");
const TOO_LARGE: Error = Error("the picture has too many pixels");

/// A number for a field of so many bits. A writer asks here for each one that goes with the
/// picture, so that one without room is an error and not a damaged file.
fn field(value: usize, bits: u32) -> Result<u32> {
    match value as u64 >> bits {
        0 => Ok(value as u32),
        _ => Err(Error("the picture is too large for its format")),
    }
}
/// Have room for MORE behind what is there, of WHOLE in the end.
fn grow<T>(own: &mut Vec<T>, more: usize, whole: usize) {
    if own.capacity() - own.len() < more {
        let most = whole.saturating_sub(own.len()).max(more);
        own.reserve_exact(own.len().max(1 << 16).clamp(more, most));
    }
}

/// What colors the pixels of a picture can have.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Colors {
    /// Any, and nothing shines through.
    Full,
    /// Any, and each pixel hides what it says.
    Alpha,
    /// Those of a palette of 256 or fewer.
    Palette,
}
#[derive(Clone, Copy, Debug)]
struct Shape {
    width: usize,
    height: usize,
    colors: Colors,
}
impl Shape {
    /// Nothing is made for a picture before this said that it is not too large.
    fn check(self, most: u64) -> Result<Self> {
        match self.width as u64 * self.height as u64 {
            0 => Err(Error("the picture has no pixels")),
            count if count > most => Err(TOO_LARGE),
            _ => Ok(self),
        }
    }
}

/// What takes the rows of a picture, from the first to the last.
trait Rows {
    /// The answer is how many pixels, in both directions, shall come as their mean: 1, 2, 4, or 8,
    /// but not more than MOST. Some kinds have a quick way to do that.
    fn start(&mut self, shape: Shape, most: usize) -> Result<usize>;
    fn row(&mut self, pixels: &[Pixel]);
}

/// A picture as a whole.
#[derive(Clone)]
struct Picture {
    width: usize,
    height: usize,
    colors: Colors,
    pixels: Vec<Pixel>,
}
impl Picture {
    fn empty() -> Self {
        Self {
            width: 0,
            height: 0,
            colors: Colors::Full,
            pixels: Vec::new(),
        }
    }
    #[cfg(test)]
    fn rows(&self) -> std::slice::ChunksExact<'_, Pixel> {
        self.pixels.chunks_exact(self.width)
    }
}
impl Rows for Picture {
    fn start(&mut self, shape: Shape, _most: usize) -> Result<usize> {
        (self.width, self.height, self.colors) = (shape.width, shape.height, shape.colors);
        Ok(1)
    }
    fn row(&mut self, pixels: &[Pixel]) {
        grow(&mut self.pixels, pixels.len(), self.width * self.height);
        self.pixels.extend_from_slice(pixels);
    }
}

/// The width and the height that a file says it has.
pub fn size(bytes: &[u8]) -> Option<(Kind, usize, usize)> {
    let kind = Kind::of(bytes)?;
    let (width, height) = match kind {
        Kind::Jpeg => jpeg::size(bytes),
        Kind::Png => png::size(bytes),
        Kind::Gif => gif::size(bytes),
        Kind::Webp => webp::size(bytes),
    }?;
    Some((kind, width, height))
}
fn read(bytes: &[u8], kind: Kind, most: u64, rows: &mut dyn Rows) -> Result<()> {
    match kind {
        Kind::Jpeg => jpeg::read(bytes, most, rows),
        Kind::Png => png::read(bytes, most, rows),
        Kind::Gif => gif::read(bytes, most, rows),
        Kind::Webp => webp::read(bytes, most, rows),
    }
}

fn two(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..at + 2)?;
    Some(usize::from(bytes[0]) << 8 | usize::from(bytes[1]))
}
fn two_little(bytes: &[u8], at: usize) -> Option<usize> {
    let bytes = bytes.get(at..at + 2)?;
    Some(usize::from(bytes[1]) << 8 | usize::from(bytes[0]))
}

#[cfg(test)]
mod tests;
