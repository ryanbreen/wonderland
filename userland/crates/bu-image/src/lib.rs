//! The root of a system in a disk image, for the option --image: its file system is mounted through a
//! loop device where this process alone sees it.
//!
//! The image is opened once, and all that follows goes by this open file, whatever its name leads to
//! by then. It is locked for as long as it is in use, and nobody else may have it mounted meanwhile:
//! two that write to one file system destroy it.
//!
//! The mount is in a mount namespace of its own, and the loop device lets go of the image with its last
//! user (LO_FLAGS_AUTOCLEAR of loop(4)). So however the process ends, by a signal too, the kernel
//! takes both away, and the lock with them. mount_namespaces(7) tells of that.
#![forbid(unsafe_code)]
use bu_loop::{Loops, System};
use bu_opt::{Parsed, Spec};
use bu_part::{types, Table};
use bu_probe::{identify, Signature, Window};
use bu_sys::{accounts, disk, errno, launch, loopdev, namespace, unmount};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileExt, FileTypeExt, MetadataExt, OpenOptionsExt},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long somebody else may keep the image. A command that has just ended does for a moment.
const TURN: Duration = Duration::from_secs(2);
/// Where the file system is mounted.
const PLACE: &str = "/run/systemd/mount-rootfs";

// The flags of mount(2).
const READ_ONLY: u64 = 1;
const NO_SUID: u64 = 2;
const NO_DEVICES: u64 = 4;
const NO_PROGRAMS: u64 = 8;
const RECURSIVE: u64 = 1 << 14;
const PRIVATE: u64 = 1 << 18;
/// Of umount2(2): the kernel finishes when the last user is gone.
const DETACH: u32 = 2;
// Of flock(2).
const SHARED: i32 = 1;
const EXCLUSIVE: i32 = 2;
const NOT_WAITING: i32 = 4;

/// An image that is mounted, until this goes. A record lock is on it for as long as its file is open.
pub struct Image(#[allow(dead_code)] File);

impl Drop for Image {
    fn drop(&mut self) {
        // What was written is in the image before the command has ended.
        let place = OsStr::new(PLACE);
        if unmount(place, 0).is_err() {
            let _ = unmount(place, DETACH);
        }
    }
}

/// Mounts what --image names, if it is among the arguments, and puts a --root for it in front of
/// them. `writes` says whether these arguments change something.
pub fn given(
    table: &[Spec],
    args: &mut Vec<OsString>,
    writes: impl Fn(&Parsed<'_>) -> bool,
) -> Result<Option<Image>, String> {
    // The command itself says what is wrong with them.
    let Ok(parsed) = bu_opt::getopt_native(table, args) else {
        return Ok(None);
    };
    let last = |name| {
        let mut all = parsed.options.iter().rev().filter(|o| o.name == name);
        let value = all.next().and_then(|option| option.value);
        value.filter(|value| !value.is_empty())
    };
    let told = ["help", "version"];
    let Some(file) = last("image") else {
        return Ok(None);
    };
    if parsed.options.iter().any(|o| told.contains(&o.name)) {
        return Ok(None);
    }
    if last("root").is_some() {
        let text =
            "Please specify either --root= or --image=, the combination of both is not supported.";
        return Err(text.into());
    }
    let image = mount(Path::new(file), writes(&parsed))?;
    args.insert(0, format!("--root={PLACE}").into());
    Ok(Some(image))
}

/// The type of a partition for Linux that says no more, which is 83 in the older kind of table.
const PLAIN: &str = "Linux filesystem";

/// A part of an image that has a file system: where it is, in bytes, and the kind.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    start: u64,
    size: u64,
    kind: &'static str,
}

/// The one that has the root of a system: the image itself, the partition whose type says so by the
/// Discoverable Partitions Specification, or the only one of the type for Linux in general.
fn root(file: &mut File) -> Result<Part, String> {
    let read = |e: io::Error| errno::reason(&e);
    let all = bu_probe::size(file).map_err(read)?;
    let whole = system(&identify(file).map_err(read)?);
    if let Some(kind) = whole? {
        return Ok(Part {
            start: 0,
            size: all,
            kind,
        });
    }
    let none = "there is no root of a system in it that is known here";
    let table = Table::load(file).map_err(|e| errno::reason(&e))?;
    let table = table.ok_or(none)?;
    let sector = table.sector as u64;
    let mut found = Vec::new();
    for (_, part) in table.parts() {
        // Bit 63 says that nobody is to use the partition on his own.
        if table.is_gpt() && part.attributes as u64 >> 63 == 1 {
            continue;
        }
        let (start, size) = (part.start as u64 * sector, part.size as u64 * sector);
        if start >= all || size == 0 {
            continue;
        }
        let of = types::GPT.iter().filter(|_| table.is_gpt());
        let mut of = of.filter(|(id, _)| part.kind.eq_ignore_ascii_case(id));
        let name = of.next().map_or("", |(_, name)| name);
        let plain = !table.is_gpt() && part.kind == "83";
        found.push((if plain { PLAIN } else { name }, start, size));
    }
    let mut look = |(start, size): (u64, u64)| -> Result<Option<Part>, String> {
        let mut window = Window::partition(&mut *file, start, size.min(all - start));
        let kind = system(&identify(&mut window).map_err(read)?)?;
        Ok(kind.map(|kind| Part { start, size, kind }))
    };
    let own = match std::env::consts::ARCH {
        "aarch64" => "Linux root (ARM-64)",
        _ => "Linux root (x86-64)",
    };
    // The first one of this machine's kind counts.
    if let Some(&(_, start, size)) = found.iter().find(|(name, ..)| *name == own) {
        let part = look((start, size))?;
        return part
            .ok_or_else(|| "its root partition has no file system that is known here".into());
    }
    // One that is encrypted counts, and what has no file system or FAT is not for a root.
    let plain = found.iter().filter(|(name, ..)| *name == PLAIN);
    let mut plain: Vec<_> = plain
        .filter_map(|&(_, start, size)| look((start, size)).transpose())
        .collect();
    match (plain.pop(), plain.is_empty()) {
        (None, _) => Err(none.into()),
        (Some(one), true) => one,
        _ => Err("no partition says that it is the root, and several could be".into()),
    }
}

/// The file system that these marks tell of, if it can have the root of a system.
fn system(marks: &[Signature]) -> Result<Option<&'static str>, String> {
    let Some(mark) = marks.iter().find(|mark| !mark.partition) else {
        return Ok(None);
    };
    match mark.usage() {
        "filesystem" => Ok(Some(mark.kind).filter(|kind| *kind != "vfat")),
        "crypto" | "raid" => Err(format!("it is a {}, and no file system", mark.kind)),
        _ => Ok(None),
    }
}

/// Tries again for a while as long as somebody else has it.
fn patiently<T>(mut take: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let begun = Instant::now();
    loop {
        match take() {
            Err(e) if is_busy(&e) && begun.elapsed() < TURN => {
                std::thread::sleep(Duration::from_millis(20));
            }
            done => return done,
        }
    }
}

fn is_busy(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ResourceBusy | io::ErrorKind::WouldBlock
    )
}

/// Opens an image or a disk. open(2) with O_EXCL refuses a disk that is mounted, or of which a
/// partition is, and nobody can mount it while it is open.
fn open(path: &Path, write: bool) -> io::Result<File> {
    let wrong = |text: &str| io::Error::new(io::ErrorKind::InvalidInput, text);
    let kind = fs::metadata(path)?.file_type();
    if kind.is_dir() {
        return Err(wrong("it is a folder, which --root takes"));
    }
    if !kind.is_file() && !kind.is_block_device() {
        return Err(wrong("it is not a file or a disk"));
    }
    // Nothing that has come to its place since is waited for.
    let mut flags = bu_sys::OpenFlags::NONBLOCK as i32;
    if kind.is_block_device() {
        flags |= bu_sys::OpenFlags::EXCL as i32;
    }
    let mut open = OpenOptions::new();
    let file = open
        .read(true)
        .write(write)
        .custom_flags(flags)
        .open(path)?;
    if file.metadata()?.file_type() != kind {
        return Err(wrong("another file came to its place"));
    }
    Ok(file)
}

/// Has the image for this process alone, or with others that only read it: by flock(2), and by the
/// record locks that virtual machines have on their disks.
fn lock(file: &File, write: bool) -> io::Result<()> {
    let how = if write { EXCLUSIVE } else { SHARED };
    launch::lock_number(file.as_raw_fd(), how | NOT_WAITING)?;
    let free = match write {
        true => accounts::try_lock_whole_file(file.as_fd())?,
        false => !accounts::is_record_locked(file.as_fd())?,
    };
    free.then_some(())
        .ok_or_else(|| io::ErrorKind::WouldBlock.into())
}

/// A loop device of this process, open so that it stays until it is mounted.
struct Device {
    path: PathBuf,
    open: File,
}

impl Device {
    fn new(file: &File, setup: &loopdev::Setup) -> io::Result<Self> {
        let mut loops = Loops {
            root: Path::new("/"),
            kernel: &mut System,
        };
        let (path, open) = loops.attach_open(file, setup)?;
        Ok(Self { path, open })
    }

    /// Whether no other loop device changes what this one shows, or shows what this one changes.
    fn is_alone(&self, file: &File, write: bool) -> io::Result<()> {
        let own = bu_mount::device(self.open.metadata()?.rdev());
        let (others, sure) = bu_probe::loops_over(file)?;
        let mut others = others.iter().filter(|(number, _)| *number != own);
        match sure && !others.any(|(_, writable)| write || *writable) {
            true => Ok(()),
            false => Err(io::ErrorKind::ResourceBusy.into()),
        }
    }

    fn mount(&self, kind: &str, flags: u64, data: &str) -> io::Result<()> {
        let flags = flags | NO_SUID | NO_DEVICES | NO_PROGRAMS;
        let (device, place) = (self.path.as_os_str(), OsStr::new(PLACE));
        disk::attach(device, place, OsStr::new(kind), flags, OsStr::new(data))
    }
}

fn mount(path: &Path, write: bool) -> Result<Image, String> {
    let shown = bu_quote::diagnostic(path);
    let failed = |why: &str| format!("Failed to use the image {shown}: {why}");
    let wrong = |e: io::Error| failed(&errno::reason(&e));
    let mut file = patiently(|| open(path, write)).map_err(|e| match e.kind() {
        io::ErrorKind::InvalidInput if e.raw_os_error().is_none() => failed(&e.to_string()),
        io::ErrorKind::ResourceBusy => failed("it is in use, or a partition of it is"),
        _ => wrong(e),
    })?;
    patiently(|| lock(&file, write)).map_err(|e| match is_busy(&e) {
        true => failed("another program has it locked, as a virtual machine does with its disk"),
        false => wrong(e),
    })?;
    let part = root(&mut file).map_err(|why| failed(&why))?;
    // From here on nobody else sees what is mounted.
    let alone = namespace::unshare(namespace::NEWNS).and_then(|()| {
        let none = OsStr::new("none");
        let flags = RECURSIVE | PRIVATE;
        disk::attach(none, OsStr::new("/"), OsStr::new(""), flags, OsStr::new(""))
    });
    alone.map_err(|e| match e.kind() {
        io::ErrorKind::PermissionDenied => failed("only root can mount it"),
        io::ErrorKind::Unsupported => failed("this system has no loop devices"),
        _ => failed(&format!("no mount namespace: {}", errno::reason(&e))),
    })?;
    // Only for people who look at the loop device.
    let name = std::path::absolute(path).map_err(wrong)?;
    let device = |write: bool| -> Result<Device, String> {
        let setup = loopdev::Setup {
            offset: part.start,
            size_limit: if part.start == 0 { 0 } else { part.size },
            flags: loopdev::AUTOCLEAR | if write { 0 } else { loopdev::READ_ONLY },
            sector_size: 0,
            reference: name.as_os_str().as_bytes().to_vec(),
        };
        let device = Device::new(&file, &setup)
            .map_err(|e| failed(&format!("no loop device: {}", errno::reason(&e))))?;
        patiently(|| device.is_alone(&file, write)).map_err(|e| match is_busy(&e) {
            true => failed("another loop device has it too"),
            false => wrong(e),
        })?;
        Ok(device)
    };
    let unusable = |e: io::Error| {
        let why = errno::reason(&e);
        failed(&format!("its {} cannot be mounted: {why}", part.kind))
    };
    fs::create_dir_all(PLACE).map_err(|e| failed(&format!("{PLACE}: {}", errno::reason(&e))))?;
    let shown_only = device(false)?;
    if !write {
        // A journal stays as it is. ext4(5) and xfs(5) have a word for that, and with any other file
        // system, or a kernel that does not know the word, the device takes no writes.
        let word = match part.kind {
            "ext3" | "ext4" => "noload",
            "xfs" => "norecovery",
            _ => "",
        };
        let mut done = shown_only.mount(part.kind, READ_ONLY, word);
        if done.is_err() && !word.is_empty() {
            done = shown_only.mount(part.kind, READ_ONLY, "");
        }
        done.map_err(unusable)?;
        return Ok(Image(file));
    }
    // A file system that wants to write before it can be read was not unmounted. Whether what its
    // journal has is still good is for whoever knows where the image comes from.
    let unclean = || {
        failed(&format!(
            "its {} was not unmounted, and has a journal that is to be replayed first: mount it once, or run fsck on it",
            part.kind
        ))
    };
    if is_unclean(&file, &part).map_err(wrong)? {
        return Err(unclean());
    }
    match shown_only.mount(part.kind, READ_ONLY, "") {
        Ok(()) => unmount(OsStr::new(PLACE), 0).map_err(wrong)?,
        Err(e) if is_refused(&e) => return Err(unclean()),
        // The mount for writing tells what is wrong.
        Err(_) => {}
    }
    drop(shown_only);
    device(true)?.mount(part.kind, 0, "").map_err(unusable)?;
    let image = Image(file);
    // A kernel can mount what it only knows to read.
    if !is_writable().map_err(wrong)? {
        let why = format!("this system can only read its {}", part.kind);
        return Err(failed(&why));
    }
    Ok(image)
}

/// Whether an ext3 or ext4 says that its journal is to be replayed, as dumpe2fs(8) shows it with
/// needs_recovery. Not every kernel refuses to show one of these without a replay.
fn is_unclean(file: &File, part: &Part) -> io::Result<bool> {
    const NEEDED: u64 = 1024 + 96;
    const RECOVERY: u32 = 1 << 2;
    if !matches!(part.kind, "ext3" | "ext4") {
        return Ok(false);
    }
    let mut needed = [0; 4];
    file.read_exact_at(&mut needed, part.start + NEEDED)?;
    Ok(u32::from_le_bytes(needed) & RECOVERY != 0)
}

/// What a mount says of a device that takes no writes and would need one.
fn is_refused(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem
    )
}

fn is_writable() -> io::Result<bool> {
    let mounts = bu_mount::mounts()?;
    let own = mounts.iter().rfind(|mount| mount.target == PLACE);
    let read_only = |options: &OsStr| options.as_bytes().split(|b| *b == b',').any(|o| o == b"ro");
    Ok(own.is_some_and(|own| !read_only(&own.options) && !read_only(&own.super_options)))
}

#[cfg(test)]
mod tests;
