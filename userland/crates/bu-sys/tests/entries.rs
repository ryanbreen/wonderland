//! Check descriptor operations against std on the same objects.
#![cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]

use bu_sys::{directory_names, Directory, Entry, Status};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{symlink, FileTypeExt, MetadataExt},
        },
    },
    path::{Path, PathBuf},
    process::Command,
    time::UNIX_EPOCH,
};

struct Temp(PathBuf);
impl Temp {
    fn new(label: &str) -> io::Result<Self> {
        let root = std::env::temp_dir().join(format!("bu-{label}-{}", std::process::id()));
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn entry<'a>(parent: &'a File, name: &'a str) -> Entry<'a> {
    Entry {
        parent: Some(parent),
        name: Path::new(name),
    }
}

#[cfg(target_os = "freebsd")]
#[test]
fn freebsd_files() -> io::Result<()> {
    use bu_sys::{Access, OpenFlags};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let temp = Temp::new("open")?;
    let file = temp.0.join("file");
    let fifo = temp.0.join("pipe");
    let link = temp.0.join("link");
    fs::write(&file, b"data")?;
    symlink("file", &link)?;
    symlink("loop", temp.0.join("loop"))?;
    let open = |path: &Path, flags: u32| {
        File::options()
            .read(true)
            .custom_flags(flags as i32)
            .open(path)
    };
    // FreeBSD open(2) and intro(2) distinguish EMLINK from ELOOP.
    assert_eq!(
        open(&link, OpenFlags::NOFOLLOW).unwrap_err().raw_os_error(),
        Some(31)
    );
    assert_eq!(
        File::open(temp.0.join("loop")).unwrap_err().raw_os_error(),
        Some(62)
    );
    open(&file, OpenFlags::NOFOLLOW)?;
    open(&temp.0, OpenFlags::DIRECTORY)?;
    assert_eq!(
        open(&file, OpenFlags::DIRECTORY).unwrap_err().kind(),
        io::ErrorKind::NotADirectory
    );
    bu_sys::make_node(&fifo, bu_sys::S_IFIFO | 0o600, 0)?;
    let mut reader = open(&fifo, OpenFlags::NONBLOCK)?;
    let _writer = File::options().write(true).open(&fifo)?;
    assert_eq!(
        std::io::Read::read(&mut reader, &mut [0])
            .unwrap_err()
            .kind(),
        io::ErrorKind::WouldBlock
    );
    for (path, kind) in [(&file, '-'), (&link, 'l'), (&temp.0, 'd')] {
        let status = Status {
            st_mode: fs::symlink_metadata(path)?.mode(),
            ..Default::default()
        };
        assert_eq!(
            (status.is_file(), status.is_symlink(), status.is_dir()),
            (kind == '-', kind == 'l', kind == 'd')
        );
    }
    assert_eq!(fs::metadata(&fifo)?.mode() & 0o170000, bu_sys::S_IFIFO);
    assert_eq!(
        fs::metadata("/dev/null")?.mode() & 0o170000,
        bu_sys::S_IFCHR
    );
    assert!(bu_sys::mode_string(bu_sys::S_IFBLK).starts_with('b'));
    for (i, mode) in [0o400, 0o200, 0o100].into_iter().enumerate() {
        fs::set_permissions(&file, fs::Permissions::from_mode(mode))?;
        for (j, access) in [Access::READ, Access::WRITE, Access::EXECUTE]
            .into_iter()
            .enumerate()
        {
            assert_eq!(
                bu_sys::check_access(file.as_os_str().as_bytes(), access).is_ok(),
                i == j
            );
        }
    }
    Ok(())
}

#[test]
fn status_fields() -> io::Result<()> {
    let tmp = Temp::new("status-fields")?;
    let root = &tmp.0;
    let dir = File::open(root)?;
    let file = root.join("file");
    fs::write(&file, b"content")?;
    fs::hard_link(&file, root.join("another"))?;
    symlink("file", root.join("link"))?;
    bu_sys::make_node(&root.join("pipe"), bu_sys::S_IFIFO | 0o600, 0)?;
    bu_sys::set_file_times(
        &file,
        (1234567890, 123456789),
        (1234567891, 987654321),
        false,
    )?;
    for name in [".", "file", "link", "pipe", "/dev/null"] {
        let m = fs::symlink_metadata(root.join(name))?;
        assert_eq!(
            entry(&dir, name).status()?,
            Status {
                st_dev: m.dev(),
                st_ino: m.ino(),
                st_nlink: m.nlink(),
                st_mode: m.mode(),
                st_uid: m.uid(),
                st_gid: m.gid(),
                st_rdev: m.rdev(),
                st_size: m.size() as i64,
                st_blksize: m.blksize() as i64,
                st_blocks: m.blocks() as i64,
                st_atime: m.atime(),
                st_atime_nsec: m.atime_nsec(),
                st_mtime: m.mtime(),
                st_mtime_nsec: m.mtime_nsec(),
                st_ctime: m.ctime(),
                st_ctime_nsec: m.ctime_nsec(),
            },
            "{name}"
        );
    }
    Ok(())
}

#[test]
fn pinned_entries() -> io::Result<()> {
    let tmp = Temp::new("pin")?;
    let root = &tmp.0;
    let original = root.join("original");
    let moved = root.join("moved");
    fs::create_dir(&original)?;
    fs::create_dir(original.join("child"))?;
    symlink("child", original.join("alias"))?;
    fs::write(original.join("leaf"), b"old")?;
    let parent = Entry {
        parent: None,
        name: &original,
    }
    .pin_directory_nofollow()?;
    extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // fcntl(2), F_GETFD as in process_and_descriptors. Compare with std.
    // SAFETY: F_GETFD takes no pointer.
    let flags = |dir: &File| unsafe { fcntl(dir.as_raw_fd(), 1) };
    assert_eq!(flags(&parent), flags(&File::open(&original)?));
    assert!(flags(&parent) > 0);
    fs::rename(&original, &moved)?;
    fs::create_dir(&original)?;
    fs::write(original.join("leaf"), b"replacement")?;
    let alias = entry(&parent, "alias");
    let leaf = entry(&parent, "leaf");
    assert_eq!(
        alias.open_directory().unwrap_err().kind(),
        io::ErrorKind::NotADirectory
    );
    assert_eq!(
        alias.open_read_nofollow().unwrap_err().raw_os_error(),
        Some(bu_sys::errno::ELOOP)
    );
    assert!(alias.pin_directory_nofollow().is_err());
    assert!(leaf.open_directory().is_err());
    assert!(leaf.is_writable());
    assert_eq!(leaf.status()?.st_size, 3);
    let child = entry(&parent, "child");
    assert_eq!(
        alias.pin_directory()?.metadata()?.ino(),
        child.open_directory()?.metadata()?.ino()
    );
    #[cfg(target_os = "linux")]
    assert!(directory_names(&parent).is_err()); // O_PATH permits lookup only.
    child.remove(true)?;
    assert!(!alias.is_writable());
    alias.remove(false)?;
    leaf.remove(false)?;
    assert!(!moved.join("leaf").exists());
    assert_eq!(fs::read(original.join("leaf"))?, b"replacement");
    Ok(())
}

#[test]
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn search_only_pin() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let tmp = Temp::new("search")?;
    let child = tmp.0.join("child");
    fs::create_dir(&child)?;
    let expected = fs::metadata(&child)?.ino();
    let parent = Entry {
        parent: None,
        name: &tmp.0,
    };
    let lookup = || -> io::Result<_> {
        let pin = parent.pin_directory()?;
        let child = entry(&pin, "child");
        Ok((
            child.status()?.st_ino,
            child.open_directory()?.metadata()?.ino(),
        ))
    };
    fs::set_permissions(&tmp.0, fs::Permissions::from_mode(0o311))?;
    let result = lookup();
    fs::set_permissions(&tmp.0, fs::Permissions::from_mode(0o700))?;
    assert_eq!(result?, (expected, expected));
    Ok(())
}

#[test]
fn remaining_names() -> io::Result<()> {
    let tmp = Temp::new("names")?;
    let root = &tmp.0;
    for name in [".hidden", "a\nb", "δ", &"x".repeat(240)] {
        File::create_new(root.join(name))?;
    }
    if !cfg!(target_os = "macos") {
        File::create_new(root.join(OsStr::from_bytes(b"raw\xff")))?;
    }
    let dir = File::open(root)?;
    let mut expected = fs::read_dir(root)?
        .map(|item| item.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    let file = File::open(root.join(".hidden"))?;
    assert!(directory_names(&file).is_err());
    let mut names = directory_names(&dir)?;
    names.sort();
    expected.sort();
    assert_eq!(names, expected);
    assert!(directory_names(&dir)?.is_empty());
    assert!(dir.metadata()?.is_dir());

    fs::create_dir(root.join("child"))?;
    symlink("child", root.join("link"))?;
    bu_sys::make_node(&root.join("pipe"), bu_sys::S_IFIFO | 0o600, 0)?;
    let mut dots = 0;
    let mut kinds = Vec::new();
    Directory::new(File::open(root)?)?.visit(|name, kind, inode| {
        let found = fs::symlink_metadata(root.join(name))?;
        assert!(name == ".." || inode == found.ino(), "{name:?}");
        let mode = found.mode();
        dots += usize::from(name == "." || name == "..");
        // A file system may leave the kind out.
        kinds.push((name.to_owned(), kind == 0 || kind == mode & 0o170000));
        Ok(true)
    })?;
    assert_eq!((dots, kinds.len()), (2, expected.len() + 5));
    assert!(kinds.iter().all(|kind| kind.1), "{kinds:?}");
    let mut seen = 0;
    Directory::new(File::open(root)?)?.visit(|_, _, _| {
        seen += 1;
        Ok(seen < 3)
    })?;
    assert_eq!(seen, 3);
    Ok(())
}

#[test]
fn timestamp_markers() -> io::Result<()> {
    let tmp = Temp::new("markers")?;
    let file = tmp.0.join("file");
    let fd = File::create_new(&file)?;
    symlink("file", tmp.0.join("link"))?;
    let link = tmp.0.join("link");
    let stamp = (1234567890, 123456789);
    let now = (0, 0x3fff_ffff);
    let omit = (0, 0x3fff_fffe);
    bu_sys::set_file_times(&link, stamp, stamp, true)?;
    bu_sys::set_file_times(&file, stamp, (0, 0), false)?;
    // Bracket UTIME_NOW with the same filesystem clock. Linux tmpfs can
    // report the last clock tick even after CLOCK_REALTIME has advanced.
    let clock = |name| File::create_new(tmp.0.join(name))?.metadata()?.modified();
    let before = clock("before")?;
    bu_sys::set_file_times(&link, omit, now, true)?;
    bu_sys::datetime::set_fd_times(fd.as_raw_fd(), now, omit)?;
    let range = before..=clock("after")?;
    let m = fs::symlink_metadata(link)?;
    assert_eq!((m.atime(), m.atime_nsec()), stamp);
    assert!(range.contains(&m.modified()?));
    assert!(range.contains(&fd.metadata()?.accessed()?));
    assert_eq!(fd.metadata()?.modified()?, UNIX_EPOCH);
    Ok(())
}

#[test]
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn device_numbers() -> io::Result<()> {
    use bu_sys::device::{encode, major, minor};
    for name in ["/dev/null", "/dev/zero", "/dev/tty", "/dev/random"] {
        let raw = fs::metadata(name)?.rdev();
        let output = Command::new("/usr/bin/stat")
            .args(["-f", "%Hr %Lr", name])
            .output()?;
        assert!(output.status.success());
        assert_eq!(
            output.stdout,
            format!("{} {}\n", major(raw), minor(raw)).as_bytes()
        );
        assert_eq!(encode(major(raw), minor(raw)), raw);
    }
    Ok(())
}

#[test]
fn node_mode() -> io::Result<()> {
    // Isolate the process-wide umask from concurrent tests.
    if std::env::var_os("BU_NODE_CHILD").is_none() {
        assert!(Command::new(std::env::current_exe()?)
            .env("BU_NODE_CHILD", "1")
            .args(["--exact", "node_mode"])
            .status()?
            .success());
        return Ok(());
    }
    let tmp = Temp::new("node")?;
    let fifo = tmp.0.join("fifo");
    let mask = bu_sys::replace_umask(0o027);
    bu_sys::make_node(&fifo, bu_sys::S_IFIFO | 0o666, 0)?;
    assert_eq!(bu_sys::replace_umask(mask), 0o027);
    let m = fs::metadata(&fifo)?;
    assert!(m.file_type().is_fifo());
    assert_eq!(m.mode() & 0o777, 0o640);
    // An occupied path cannot create a device, even under a privileged account.
    let err = bu_sys::make_node(
        &fifo,
        bu_sys::S_IFCHR | 0o600,
        fs::metadata("/dev/null")?.rdev(),
    )
    .unwrap_err();
    assert!(
        matches!(
            err.kind(),
            io::ErrorKind::AlreadyExists | io::ErrorKind::PermissionDenied
        ),
        "{err}"
    );
    Ok(())
}

// makedev(3), and stat(1) %Hr with synthetic stat(2) records. Real devfs
// nodes on the release VM exercise only the low byte. See freebsd-vm.md.
#[cfg(target_os = "freebsd")]
#[test]
fn high_device_numbers() {
    use bu_sys::device::{encode, major, minor};
    for (raw, hi, lo) in [
        (256, 1, 0),
        (65536, 0, 65536),
        (4294967296, 0, 256),
        (4294969132, 7, 300),
        (1099511627776, 256, 0),
        (281474976710656, 65536, 0),
        (72057594037927936, 16777216, 0),
        (u64::MAX, u64::MAX, u64::MAX),
    ] {
        assert_eq!((major(raw), minor(raw)), (hi, lo));
        assert_eq!(encode(hi, lo), raw);
    }
}

/// A static program once opened the file for reading instead, which needs permission, and
/// asks the driver of a device.
#[cfg(target_os = "linux")]
#[test]
fn a_pinned_file_is_not_open_for_reading() -> io::Result<()> {
    use std::io::Read;
    let path = std::env::temp_dir().join(format!("bu-sys-pin-{}", std::process::id()));
    fs::write(&path, b"text")?;
    let mut held = bu_sys::pin(&path)?;
    fs::remove_file(&path)?;
    assert_eq!(held.metadata()?.len(), 4);
    let refused = held.read(&mut [0]).unwrap_err();
    assert_eq!(refused.raw_os_error(), Some(bu_sys::errno::EBADF));
    Ok(())
}

/// Each hard link has the name that the directory has for it, in whatever way it is written.
#[cfg(target_os = "macos")]
#[test]
fn stored_names() -> io::Result<()> {
    let temp = Temp::new("stored")?;
    let dir = File::open(&temp.0)?;
    fs::write(temp.0.join("Caf\u{e9}"), "")?;
    fs::hard_link(temp.0.join("Caf\u{e9}"), temp.0.join("Other"))?;
    symlink("nowhere", temp.0.join("link"))?;
    let long = "n".repeat(255);
    fs::write(temp.0.join(&long), "")?;
    for name in ["Caf\u{e9}", "Other", "link", &long] {
        assert_eq!(entry(&dir, name).stored_name()?, name);
    }
    let other = entry(&dir, "Cafe\u{301}").stored_name()?;
    assert_eq!(other, "Caf\u{e9}");
    if temp.0.join("LINK").is_symlink() {
        assert_eq!(entry(&dir, "oTHER").stored_name()?, "Other");
    }
    let missing = entry(&dir, "missing").stored_name().unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    Ok(())
}
