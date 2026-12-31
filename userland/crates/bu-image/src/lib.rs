//! The root of a system in a disk image, for the option --image: its file system is mounted through a
//! loop device where this process alone sees it.
//!
//! The mount is in a mount namespace of its own, and the loop device lets go of the image with its last
//! user (LO_FLAGS_AUTOCLEAR of loop(4)). So however the process ends, by a signal too, the kernel
//! takes both away. mount_namespaces(7) tells of that.
#![forbid(unsafe_code)]
use bu_loop::{Held, Loops, NoDevice, System};
use bu_opt::{Parsed, Spec};
use bu_part::{types, Table};
use bu_probe::{identify, Signature, Window};
use bu_sys::{disk, errno, loopdev, namespace, unmount};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io,
    os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// How long somebody else may keep a loop device of the image that can only be read.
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

/// An image that is mounted, until this goes.
pub struct Image(());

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

/// A part of an image that has a file system: where it is, in bytes, and the kind.
#[derive(Clone, Debug, PartialEq)]
struct Part {
    start: u64,
    size: u64,
    kind: &'static str,
}

/// The one that has the root of a system: the image itself, the partition whose type says so by the
/// Discoverable Partitions Specification, or the only one that has a file system.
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
    let none = "there is no partition table or file system in it that is known here";
    let table = Table::load(file).map_err(|e| errno::reason(&e))?;
    let table = table.ok_or(none)?;
    let sector = table.sector as u64;
    let mut found = Vec::new();
    for (_, part) in table.parts() {
        // Bit 63 says that nobody is to use the partition on his own.
        if table.gpt && part.attributes as u64 >> 63 == 1 {
            continue;
        }
        let (start, size) = (part.start as u64 * sector, part.size as u64 * sector);
        if start >= all || size == 0 {
            continue;
        }
        let of = types::GPT.iter().filter(|_| table.gpt);
        let mut of = of.filter(|(id, _)| part.kind.eq_ignore_ascii_case(id));
        let name = of.next().map_or("", |(_, name)| name);
        found.push((name, start, size));
    }
    let mut look = |(start, size): (u64, u64)| -> Result<Option<Part>, String> {
        let mut window = Window::new(&mut *file, start, size.min(all - start));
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
    let mut systems = Vec::new();
    for (_, start, size) in found {
        // One that is encrypted is none that could be used.
        systems.extend(look((start, size)).unwrap_or(None));
    }
    match &systems[..] {
        [] => Err(none.into()),
        [one] => Ok(one.clone()),
        _ => Err("no partition says that it is the root, and several have a file system".into()),
    }
}

/// The file system that these marks tell of.
fn system(marks: &[Signature]) -> Result<Option<&'static str>, String> {
    let Some(mark) = marks.iter().find(|mark| !mark.partition) else {
        return Ok(None);
    };
    match mark.usage() {
        "filesystem" => Ok(Some(mark.kind)),
        "crypto" | "raid" => Err(format!("it is a {}, and no file system", mark.kind)),
        _ => Ok(None),
    }
}

fn mount(path: &Path, write: bool) -> Result<Image, String> {
    let shown = bu_quote::diagnostic(path);
    let failed = |why: &str| format!("Failed to use the image {shown}: {why}");
    let wrong = |e: io::Error| failed(&errno::reason(&e));
    let kind = fs::metadata(path).map_err(wrong)?.file_type();
    if kind.is_dir() {
        return Err(failed("it is a folder, which --root takes"));
    }
    if !kind.is_file() && !kind.is_block_device() {
        return Err(failed("it is not a file or a disk"));
    }
    let mut file = File::open(path).map_err(wrong)?;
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
    let real: PathBuf = fs::canonicalize(path).map_err(wrong)?;
    let setup = loopdev::Setup {
        offset: part.start,
        size_limit: if part.start == 0 { 0 } else { part.size },
        flags: loopdev::AUTOCLEAR | if write { 0 } else { loopdev::READ_ONLY },
        sector_size: 0,
        reference: real.as_os_str().as_bytes().to_vec(),
    };
    let mounted = || {
        let active = bu_mount::mounts()?;
        Ok(active.iter().filter_map(|mount| mount.device).collect())
    };
    let mut loops = Loops {
        root: Path::new("/"),
        kernel: &mut System,
    };
    let mut share = || {
        let held = loops.share(None, &real, &setup, &mounted);
        held.map_err(|e| match e {
            NoDevice::Overlap => failed("another loop device has a part of it"),
            NoDevice::Failed(e) => failed(&format!("no loop device: {}", errno::reason(&e))),
        })
    };
    let mut held = share()?;
    if write && held.protected {
        return Err(failed("it can only be read"));
    }
    fs::create_dir_all(PLACE).map_err(|e| failed(&format!("{PLACE}: {}", errno::reason(&e))))?;
    let flags = NO_SUID | NO_DEVICES | NO_PROGRAMS | if write { 0 } else { READ_ONLY };
    let attach = |held: &Held, data: &str| {
        let (device, place) = (held.device.as_os_str(), OsStr::new(PLACE));
        disk::attach(
            device,
            place,
            OsStr::new(part.kind),
            flags,
            OsStr::new(data),
        )
    };
    let mut done = attach(&held, "");
    let refused = |done: &io::Result<()>| {
        let refused = [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::ReadOnlyFilesystem,
        ];
        done.as_ref().is_err_and(|e| refused.contains(&e.kind()))
    };
    // The device can be the read-only one of a command that has just ended, while udev still looks at it.
    let begun = Instant::now();
    while write && refused(&done) && begun.elapsed() < TURN {
        drop(held);
        std::thread::sleep(Duration::from_millis(20));
        held = share()?;
        done = attach(&held, "");
    }
    if write && refused(&done) {
        return Err(failed("another loop device has it for reading alone"));
    }
    if done.is_err() && !write {
        // One that was not unmounted wants to be repaired first, which needs a disk to write to. ext4(5) and
        // xfs(5) have a word for a mount without that.
        match part.kind {
            "ext3" | "ext4" => done = attach(&held, "noload"),
            "xfs" => done = attach(&held, "norecovery"),
            _ => {}
        }
    }
    done.map_err(|e| {
        failed(&format!(
            "its {} cannot be mounted: {}",
            part.kind,
            errno::reason(&e)
        ))
    })?;
    let image = Image(());
    // A kernel can mount what it only knows to read, as Breenix does with a journal of ext4.
    if write && !is_writable().map_err(wrong)? {
        let why = format!("this system can only read its {}", part.kind);
        return Err(failed(&why));
    }
    Ok(image)
}

fn is_writable() -> io::Result<bool> {
    let mounts = bu_mount::mounts()?;
    let own = mounts.iter().rfind(|mount| mount.target == PLACE);
    let read_only = |options: &OsStr| options.as_bytes().split(|b| *b == b',').any(|o| o == b"ro");
    Ok(own.is_some_and(|own| !read_only(&own.options) && !read_only(&own.super_options)))
}

#[cfg(test)]
mod tests;
