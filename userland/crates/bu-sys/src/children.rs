//! The names in a directory, for the programs that walk a tree.
use crate::Directory;
use std::{ffi::OsString, fs::File, io};

/// A name in a directory, and what the directory says about its file.
pub struct Child {
    pub name: OsString,
    /// The bits of the mode that say the kind, or 0 if the file system leaves
    /// that out.
    pub kind: u32,
    inode: u64,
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
    children.clear();
    Directory::new(dir.try_clone()?)?.visit(|name, kind, inode| {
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
