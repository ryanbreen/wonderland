//! Whether two files lead to the same bytes under different names: a loop device and
//! the file behind it, or a disk and one of its partitions.
use super::*;
use std::ops::Range;

/// The major number of loop devices, from the kernel's list of device numbers
/// (admin-guide/devices.txt).
const LOOP: u64 = 7;

/// What holds bytes.
#[derive(Debug, PartialEq)]
enum Holder {
    /// A file, or the name of a device: its file system, and its inode.
    File(u64, u64),
    Device((u64, u64)),
}
/// All that a part of a file leads to, and which bytes of it.
fn reach(f: &File, part: Range<u64>, found: &mut Vec<(Holder, Range<u64>)>) -> Result<()> {
    let meta = f.metadata()?;
    found.push((Holder::File(meta.dev(), meta.ino()), part.clone()));
    if !meta.file_type().is_block_device() {
        return Ok(());
    }
    let (mut device, mut part) = (bu_mount::device(meta.rdev()), part);
    found.push((Holder::Device(device), part.clone()));
    let text = |path: PathBuf| fs::read_to_string(path).unwrap_or_default();
    let mut dir = PathBuf::from(format!("/sys/dev/block/{}:{}", device.0, device.1));
    if dir.join("partition").exists() {
        // Sectors have 512 bytes there, whatever the device has.
        let start = text(dir.join("start")).trim().parse().unwrap_or(0) * 512;
        dir.push("..");
        let whole = text(dir.join("dev"));
        let numbers = whole.trim().split_once(':');
        let numbers = numbers.and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)));
        if let Some(whole) = numbers {
            part = moved(&part, start);
            device = whole;
            found.push((Holder::Device(device), part.clone()));
        }
    }
    if device.0 != LOOP {
        return Ok(());
    }
    // One without a file behind it has no status.
    if let Ok(status) = bu_sys::loopdev::status(f) {
        part = moved(&part, status.offset);
        // Behind it can be a device again.
        let name = text(dir.join("loop/backing_file"));
        if let Ok(under) = File::open(name.trim_end_matches('\n')) {
            let meta = under.metadata()?;
            if (meta.dev(), meta.ino()) == (status.device, status.inode) {
                return reach(&under, part, found);
            }
        }
        found.push((Holder::File(status.device, status.inode), part));
    }
    Ok(())
}
fn moved(part: &Range<u64>, by: u64) -> Range<u64> {
    part.start.saturating_add(by)..part.end.saturating_add(by)
}

/// Whether what is written to one file changes the other.
pub(super) fn is_shared(a: &File, b: &File) -> Result<bool> {
    let all = |f: &File| {
        let mut found = Vec::new();
        // A file can get any length.
        let size = match f.metadata()?.file_type().is_block_device() {
            true => bu_probe::size(f)?,
            false => 0,
        };
        let end = if size == 0 { u64::MAX } else { size };
        reach(f, 0..end, &mut found)?;
        Ok::<_, Error>(found)
    };
    let (a, b) = (all(a)?, all(b)?);
    Ok(a.iter().any(|(holder, part)| {
        b.iter()
            .any(|(other, its)| holder == other && part.start < its.end && its.start < part.end)
    }))
}
