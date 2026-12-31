//! A journal with a device to itself: who uses it, and what a volume says of it. From the
//! kernel.org ext4 documentation, and from devices that Debian's programs made.
use super::check::{high, put_high, MAGIC};
use super::*;
use crate::crc::crc32c;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

/// Where the superblock of a journal has the number of its users, and their UUIDs.
const COUNT: usize = 0x40;
const USERS: usize = 0x100;

/// A journal that was found on a device.
pub struct Apart {
    f: File,
    /// Where its superblock is, and what that says.
    at: usize,
    head: Vec<u8>,
    pub uuid: [u8; 16],
    /// The number of the device, as volumes note it, or 0 for an image file.
    pub number: usize,
    /// Bytes of its blocks, which are those of the volumes that use it.
    pub size: usize,
}
impl Apart {
    /// The device that a word names, which can be UUID=... or LABEL=...
    pub fn place(word: &OsStr) -> Option<PathBuf> {
        if bu_probe::tags::split(word).is_some() {
            return bu_probe::tags::device(word);
        }
        Some(word.into())
    }
    /// The device with the journal that has this UUID.
    pub fn with(uuid: &[u8]) -> Option<PathBuf> {
        let uuid = Uuid(uuid.try_into().ok()?);
        bu_probe::tags::device(OsStr::new(&format!("UUID={uuid}")))
    }
    /// Open the journal on a device, for a volume with blocks of this size.
    pub fn open(path: &Path, size: usize) -> Result<Self> {
        let journal = Self::find(path)?;
        if journal.size != size {
            return Err(Error::other("Filesystem has unexpected block size"));
        }
        Ok(journal)
    }
    /// Open the journal on a device, whatever its blocks are.
    pub fn find(path: &Path) -> Result<Self> {
        let mut f = bu_probe::image(path, true).and_then(writable)?;
        let how = How {
            any: true,
            journal: true,
            ..How::default()
        };
        let disk = Disk::open(&mut f, how)?;
        if disk.incompat() & JOURNAL_DEVICE == 0 {
            return Err(Error::other("the device is not one for a journal"));
        }
        let size = disk.size;
        // It comes in the block after that with the superblock of the device.
        let at = (1024 / size + 1) * size;
        let head = read(&mut f, at, 1024)?;
        if high(&head, 0) != MAGIC || !matches!(high(&head, 4), 3 | 4) {
            return Err(Error::other("the device has no journal"));
        }
        let meta = f.metadata()?;
        let number = if meta.file_type().is_block_device() {
            number(meta.rdev())
        } else {
            0
        };
        Ok(Self {
            f,
            at,
            head,
            uuid: disk.sb[104..120].try_into().unwrap(),
            number,
            size,
        })
    }
    /// Whether it holds changes that are not in their places yet.
    pub fn is_empty(&self) -> bool {
        high(&self.head, 28) == 0
    }
    /// The volumes that use it.
    pub fn users(&self) -> Vec<[u8; 16]> {
        users_of(&self.head)
    }
    /// Whether this open file is the device that has the journal, whatever the names are
    /// that led to both.
    pub fn is_on(&self, file: &File) -> Result<bool> {
        let (own, other) = (self.f.metadata()?, file.metadata()?);
        let is_device = |meta: &fs::Metadata| meta.file_type().is_block_device();
        Ok(match (is_device(&own), is_device(&other)) {
            (true, true) => own.rdev() == other.rdev(),
            (false, false) => (own.dev(), own.ino()) == (other.dev(), other.ino()),
            _ => false,
        })
    }
    /// Have these volumes use it.
    pub fn set_users(&mut self, users: &[[u8; 16]]) -> Result<()> {
        put_high(&mut self.head, COUNT, users.len());
        self.head[USERS..].fill(0);
        self.head[USERS..USERS + 16 * users.len()].copy_from_slice(users.as_flattened());
        if self.head[0x50] != 0 {
            self.head[0xfc..0x100].fill(0);
            let sum = crc32c(u32::MAX, &self.head);
            put_high(&mut self.head, 0xfc, sum as usize);
        }
        write(&mut self.f, self.at, &self.head)?;
        self.f.sync_all()
    }
    /// Refuse a journal that a volume cannot have. The kernel mounts none that has the journal
    /// of two volumes.
    pub fn check_for(&self, uuid: &[u8; 16]) -> Result<()> {
        if !self.is_empty() {
            return Err(Error::other(
                "the journal holds changes of another filesystem that are not in their places yet",
            ));
        }
        match self.users().iter().find(|user| *user != uuid) {
            Some(other) => Err(Error::other(format!(
                "the filesystem with the UUID {} has this journal",
                Uuid(*other)
            ))),
            None => Ok(()),
        }
    }
}
/// The volumes that the superblock of a journal names. The one of version 1 has no room for
/// that.
pub fn users_of(head: &[u8]) -> Vec<[u8; 16]> {
    let count = if high(head, 4) == 4 {
        high(head, COUNT).min(48)
    } else {
        0
    };
    let users = head[USERS..].chunks_exact(16).take(count);
    users.map(|user| user.try_into().unwrap()).collect()
}
/// To whom a journal belongs, for a message.
pub fn owners(users: &[[u8; 16]]) -> String {
    let names: Vec<_> = users.iter().map(|user| Uuid(*user).to_string()).collect();
    match names.as_slice() {
        [] => "to no filesystem".into(),
        [one] => format!("to the filesystem with the UUID {one}"),
        _ => format!("to the filesystems with the UUIDs {}", names.join(" and ")),
    }
}
/// The number of a device as the kernel keeps it in volumes: that of old where it fits.
fn number(device: u64) -> usize {
    // As stat(2) of Linux gives it: 12 and 8 bits, and what is above them further up.
    let major = (device >> 8 & 0xfff | device >> 32 & 0xffff_f000) as usize;
    let minor = (device & 0xff | device >> 12 & 0xffff_ff00) as usize;
    if major < 256 && minor < 256 {
        major << 8 | minor
    } else {
        minor & 0xff | major << 8 | (minor & !0xff) << 12
    }
}

#[test]
fn a_device_has_the_number_that_volumes_note() {
    // /dev/loop1, and the disk 259:300 with a minor number of nine bits.
    assert_eq!(number(0x701), 0x701);
    assert_eq!(number(0x11_032c), 0x11_032c);
}
