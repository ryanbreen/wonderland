//! The block that keeps two hosts from changing a volume at once: see "Multi-mount Protection"
//! in the kernel.org ext4 documentation. A host that has the volume writes another number there
//! again and again, and two numbers have a meaning of their own.
use super::header::date;
use super::layout::*;
use super::*;
use crate::crc::crc32c;
use std::time::Duration;

const MAGIC: usize = 0x4d_4d50;
/// Nobody has the volume.
pub(super) const CLEAN: usize = 0xff4d_4d50;
/// A program that checks or changes it has it. What a host writes that has it mounted is less.
pub(super) const CHECKED: usize = 0xe24d_4d50;

/// Why a volume cannot be had, and what its block says of who has it.
#[derive(Debug)]
pub struct Busy {
    pub why: String,
    pub block: Option<Vec<u8>>,
}
impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.why)
    }
}
impl std::error::Error for Busy {}
impl Busy {
    pub fn of(e: &Error) -> Option<&Self> {
        e.get_ref()?.downcast_ref()
    }
    fn error(why: impl Into<String>, block: Option<Vec<u8>>) -> Error {
        let why = why.into();
        Error::other(Self { why, block })
    }
    /// The host, the device, and the time of the last number.
    pub fn last(&self) -> Result<Option<[String; 3]>> {
        let Some(b) = &self.block else {
            return Ok(None);
        };
        let time = long(b, 8) | long(b, 12) << 32;
        let [host, name] = [&b[16..80], &b[80..112]].map(|text| spelled(field(text)));
        Ok(Some([host, name, date(&zone(), time)?]))
    }
}
/// What a number says of a volume that cannot be had without waiting.
fn taken(number: usize) -> Option<&'static str> {
    match number {
        CHECKED => Some("MMP: e2fsck being run"),
        CLEAN => None,
        n if n > CHECKED => Some("MMP: undergoing an unknown operation"),
        _ => None,
    }
}
/// How long a host that has the volume can take to write another number: the original waits as
/// long, at least 11 seconds. The manual pages allow intervals up to 300 seconds, and more is
/// not believed.
fn pause(disk: &Disk, block: &[u8]) -> Duration {
    if cfg!(test) {
        return Duration::ZERO;
    }
    let every = word(&disk.sb, 0x166).max(word(block, 112)).clamp(5, 300);
    Duration::from_secs((2 * every + 1).min(every + 60) as u64)
}
/// The block with a new number, signed by this host.
fn signed(disk: &Disk, mut block: Vec<u8>, number: usize, name: &OsStr) -> Result<Vec<u8>> {
    let time = now()?;
    put32(&mut block, 0, MAGIC);
    put32(&mut block, 4, number);
    put32(&mut block, 8, time);
    put32(&mut block, 12, time >> 32);
    let host = bu_sys::system_fields().map_or_else(|_| OsString::new(), |[_, host, ..]| host);
    let name = Path::new(name).file_name().unwrap_or_default();
    for (text, place) in [(host.as_os_str(), 16..80), (name, 80..112)] {
        let text = text.as_bytes();
        // The last byte is zero.
        let len = text.len().min(place.len() - 1);
        block[place.clone()].fill(0);
        block[place][..len].copy_from_slice(&text[..len]);
    }
    if word(&block, 112) == 0 {
        put(&mut block, 112, word(&disk.sb, 0x166).clamp(5, 300));
    }
    if disk.has_sums() {
        let sum = crc32c(disk.seed, &block[..1020]);
        put32(&mut block, 1020, sum as usize);
    }
    Ok(block)
}
/// A block for a volume that nobody has.
pub(super) fn fresh(disk: &Disk, name: &OsStr) -> Result<Vec<u8>> {
    signed(disk, vec![0; disk.size], CLEAN, name)
}

/// Refuse a volume that another program has, without a sign that this one looks at it.
pub(super) fn look(f: &mut File, disk: &Disk) -> Result<()> {
    let Some(Ok(block)) = disk.protected().map(|at| disk.protector(f, at)) else {
        return Ok(());
    };
    match taken(long(&block, 4)) {
        Some(why) => Err(Busy::error(why, Some(block))),
        None => Ok(()),
    }
}
/// Have the volume for this program. If another host does not write a number while this waits,
/// it is ours, and no other one takes it until `release`. The answer says whether there is
/// something to release.
pub(super) fn take(f: &mut File, disk: &Disk, name: &OsStr) -> Result<bool> {
    if disk.incompat() & MMP == 0 {
        return Ok(false);
    }
    let Some(at) = disk.protected() else {
        return Err(Busy::error(
            "MMP: block number beyond filesystem range",
            None,
        ));
    };
    let read = |f: &mut File| {
        let block = disk.protector(f, at);
        block.map_err(|why| Busy::error(why, None))
    };
    let mut block = read(f)?;
    let first = long(&block, 4);
    if let Some(why) = taken(first) {
        return Err(Busy::error(why, Some(block)));
    }
    let wait = pause(disk, &block);
    let rounds = if first == CLEAN { 1 } else { 2 };
    if wait * rounds > Duration::from_secs(30) {
        let text = "seconds to see whether another host uses the file system";
        writeln!(
            bu_sys::messages(),
            "Waiting {} {text}",
            (wait * rounds).as_secs()
        )?;
    }
    let mut seen = first;
    for round in 0..rounds {
        if round + 1 == rounds {
            // Two that begin at once have different numbers.
            let mut seed = [0; 4];
            if bu_sys::random_bytes(&mut seed)? != seed.len() {
                return Err(Error::other("short random read"));
            }
            seen = u32::from_le_bytes(seed) as usize % (CHECKED - 1) + 1;
            block = signed(disk, block, seen, name)?;
            write(f, at * disk.size, &block)?;
            f.sync_all()?;
        }
        std::thread::sleep(wait);
        block = read(f)?;
        if long(&block, 4) != seen {
            return Err(Busy::error("MMP: device currently active", Some(block)));
        }
    }
    let block = signed(disk, block, CHECKED, name)?;
    write(f, at * disk.size, &block)?;
    f.sync_all()?;
    Ok(true)
}
/// Let others have the volume. Its superblock says where the block is by now.
pub(super) fn release(f: &mut File, name: &OsStr) -> Result<()> {
    let disk = Disk::open(
        f,
        How {
            unchecked: true,
            any: true,
            ..How::default()
        },
    )?;
    let Some(at) = disk.protected() else {
        return Ok(());
    };
    let block = disk.protector(f, at).map_err(Error::other)?;
    if long(&block, 4) == CHECKED {
        let block = signed(&disk, block, CLEAN, name)?;
        write(f, at * disk.size, &block)?;
        f.sync_all()?;
    }
    Ok(())
}
/// Have the volume for others without a look at who has it, as a person says who knows that
/// nobody does.
pub(super) fn clear(f: &mut File, disk: &Disk, name: &OsStr) -> Result<()> {
    let Some(at) = disk.protected() else {
        return Ok(());
    };
    let block = disk.protector(f, at).or_else(|_| fresh(disk, name))?;
    write(f, at * disk.size, &signed(disk, block, CLEAN, name)?)?;
    f.sync_all()
}
