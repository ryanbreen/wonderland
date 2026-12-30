//! One file or folder, on its way from a scan or an export to the tree or to another export.
use std::io;

pub const DIRECTORY: u16 = 1;
/// Neither a file nor a folder.
pub const SPECIAL: u16 = 1 << 1;
/// It could not be read.
pub const ERROR: u16 = 1 << 2;
/// Something in it could not be read.
pub const ERROR_BELOW: u16 = 1 << 3;
/// A pattern, or a tag of a cache, leaves it out.
pub const EXCLUDED: u16 = 1 << 4;
pub const OTHER_SYSTEM: u16 = 1 << 5;
pub const KERNEL_SYSTEM: u16 = 1 << 6;
/// A file with more than one name.
pub const LINKED: u16 = 1 << 7;

/// What `-e` adds.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Extended {
    pub mtime: i64,
    pub uid: u32,
    pub gid: u32,
    pub mode: u32,
}

#[derive(Clone, Default, Debug)]
pub struct Item<'a> {
    /// The first one has a path here.
    pub name: &'a [u8],
    pub size: u64,
    pub disk: u64,
    pub device: u64,
    pub inode: u64,
    pub links: u64,
    /// An export can say so without the number of links.
    pub known_link: bool,
    pub flags: u16,
    pub extended: Option<Extended>,
}
impl Item<'_> {
    pub fn is_linked(&self) -> bool {
        self.flags & DIRECTORY == 0
            && (self.known_link || self.links > 1 || self.flags & LINKED != 0)
    }
}

/// Where items go. A folder is followed by what is in it, and then left.
pub trait Sink {
    fn item(&mut self, item: &Item) -> io::Result<()>;
    fn leave(&mut self) -> io::Result<()>;
}
