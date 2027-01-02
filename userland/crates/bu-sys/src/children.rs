//! The names in a directory, for the programs that walk a tree.
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io,
};

/// A name in a directory, and what the directory says about its file.
pub struct Child {
    pub name: OsString,
    /// The bits of the mode that say the kind, or 0 if the file system leaves
    /// that out.
    pub kind: u32,
    /// The number of the file, or of the one below it where something is mounted there.
    pub inode: u64,
}

/// As many files are found without a search by their number.
const FEW: usize = 10_000;

/// The names in an open directory without . and .., as the file system gives
/// them. Those of a large directory come by the number of the file, as from the
/// original commands, because the disk has the files in that order, and to look
/// at them or remove them in another one takes longer. In memory it does not.
pub fn children(dir: &File) -> io::Result<Vec<Child>> {
    let mut children = Vec::new();
    children_into(dir, &mut children)?;
    Ok(children)
}

/// The same, for a program that reads many directories with one list. What the list had is gone.
pub fn children_into(dir: &File, children: &mut Vec<Child>) -> io::Result<()> {
    collect(dir, children, || true)
}

/// The same as `children`, for as long as `goes_on` says yes. After that the error is `TimedOut`.
pub fn children_while(dir: &File, goes_on: impl FnMut() -> bool) -> io::Result<Vec<Child>> {
    let mut children = Vec::new();
    collect(dir, &mut children, goes_on)?;
    Ok(children)
}

fn collect(
    dir: &File,
    children: &mut Vec<Child>,
    mut goes_on: impl FnMut() -> bool,
) -> io::Result<()> {
    children.clear();
    visit_names(dir, |name, kind, inode| {
        if !goes_on() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        if name != "." && name != ".." {
            children.push(Child {
                name: name.to_owned(),
                kind,
                inode,
            });
        }
        Ok(true)
    })?;
    if children.len() > FEW && !is_in_memory(dir) {
        children.sort_by_key(|child| child.inode);
    }
    Ok(())
}

/// What `Directory::visit` does, for a directory that stays with the caller.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn visit_names(
    dir: &File,
    visit: impl FnMut(&OsStr, u32, u64) -> io::Result<bool>,
) -> io::Result<()> {
    crate::Directory::new(dir.try_clone()?)?.visit(visit)
}

/// What `Directory::visit` does, for a directory that stays with the caller. The C library
/// would ask for the names in small pieces, and has more calls for each directory.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn visit_names(
    dir: &File,
    visit: impl FnMut(&OsStr, u32, u64) -> io::Result<bool>,
) -> io::Result<()> {
    thread_local! {
        /// Room for the names, which the next directory uses again.
        static ROOM: std::cell::Cell<Vec<u8>> = const { std::cell::Cell::new(Vec::new()) };
    }
    let mut room = ROOM.take();
    room.resize(32768, 0);
    let result = visit_with(dir, &mut room, visit);
    ROOM.set(room);
    result
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn visit_with(
    dir: &File,
    room: &mut [u8],
    mut visit: impl FnMut(&OsStr, u32, u64) -> io::Result<bool>,
) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    loop {
        let len = entries(dir, room)?;
        if len == 0 {
            return Ok(());
        }
        let mut records = &room[..len];
        while !records.is_empty() {
            let (name, kind, inode, rest) =
                record(records).ok_or(io::ErrorKind::InvalidData)?;
            if !visit(OsStr::from_bytes(name), kind, inode)? {
                return Ok(());
            }
            records = rest;
        }
    }
}

/// The next records of a directory, and how many bytes they are.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn entries(dir: &File, room: &mut [u8]) -> io::Result<usize> {
    use crate::calls::{call, number};
    use std::os::fd::AsRawFd;
    let (fd, start) = (dir.as_raw_fd() as usize, room.as_mut_ptr() as usize);
    // SAFETY: the kernel writes at most room.len() bytes to that exclusive buffer.
    match unsafe { call(number::GETDENTS64, [fd, start, room.len(), 0, 0, 0]) } {
        // Somebody has removed the directory (getdents64(2)), so it has no more names.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        result => result,
    }
}

/// Split one linux_dirent64: two u64s, a u16 record length, a type byte, and
/// the NUL-terminated name.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn record(bytes: &[u8]) -> Option<(&[u8], u32, u64, &[u8])> {
    let len = u16::from_ne_bytes([*bytes.get(16)?, *bytes.get(17)?]) as usize;
    let field = bytes.get(19..len)?;
    let end = field.iter().position(|&b| b == 0)?;
    let kind = u32::from(*bytes.get(18)?) << 12;
    let inode = u64::from_ne_bytes(bytes.get(..8)?.try_into().ok()?);
    Some((&field[..end], kind, inode, &bytes[len..]))
}

#[cfg(target_os = "breenix")]
fn is_in_memory(_: &File) -> bool {
    false
}
#[cfg(not(target_os = "breenix"))]
fn is_in_memory(dir: &File) -> bool {
    use std::os::fd::AsFd;
    crate::fstatfs(dir.as_fd()).is_ok_and(|status| status.type_name() == Some("tmpfs".as_ref()))
}

#[test]
fn a_large_directory_comes_by_number() -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let root = std::env::temp_dir().join(format!("bu-children-{}", std::process::id()));
    std::fs::create_dir(&root)?;
    let list = |count: usize| -> io::Result<_> {
        let have = std::fs::read_dir(&root)?.count();
        for i in have..count {
            File::create_new(root.join(format!("{:x}", i.wrapping_mul(0x9e37_79b9) % 0xffff_ffff)))?;
        }
        let late = children_while(&File::open(&root)?, || false).err();
        assert_eq!(late.map(|e| e.kind()), Some(io::ErrorKind::TimedOut));
        let dir = File::open(&root)?;
        Ok((children(&dir)?, is_in_memory(&dir)))
    };
    let small = list(100);
    let large = list(FEW + 1);
    let numbers: io::Result<Vec<u64>> = large.as_ref().map_or(Ok(Vec::new()), |(all, _)| {
        all.iter()
            .map(|child| Ok(root.join(&child.name).symlink_metadata()?.ino()))
            .collect()
    });
    let disk: io::Result<Vec<_>> = std::fs::read_dir(&root)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect();
    std::fs::remove_dir_all(&root)?;
    assert_eq!(small?.0.len(), 100);
    let (large, in_memory) = large?;
    assert_eq!(large.len(), FEW + 1);
    if in_memory {
        assert!(large.iter().map(|child| &child.name).eq(&disk?));
    } else {
        assert!(numbers?.is_sorted());
    }
    Ok(())
}
