//! `stat`.
use super::{failed, has, options, path, value};
use bu_shell::loadable::{loadable, put_map, usage, Bytes, Flow, Loadable, Shell};
use bu_sys::{Entry, Status};
use std::os::unix::{ffi::OsStringExt, fs::MetadataExt};

pub const STAT: Loadable = loadable(
    "stat",
    stat,
    "stat [-lL] [-A aname] file",
    "Put what the system knows of a file in an associative array.",
    "The array is STAT, and has these keys: atime, blksize, blocks, ctime, device,\n\
     gid, inode, link, mtime, name, nlink, perms, rdev, size, type, and uid. The link\n\
     is what a symbolic link names, and otherwise FILE itself.\n\n\
     Options:\n\
    \x20 -A NAME    Use the array NAME\n\
    \x20 -F FORMAT  Write the times of -l in this form of strftime\n\
    \x20 -L         Tell of a symbolic link itself, not of the file that it names\n\
    \x20 -l         Write times and permissions for people\n\n\
     Exit status:\n\
     0, or 1 if FILE is not there or the array cannot change.\n",
);

/// The status of a file, or of a link itself.
pub fn status(name: &[u8], link: bool) -> std::io::Result<Status> {
    if link {
        let name = path(name);
        return Entry { parent: None, name }.status();
    }
    let found = std::fs::metadata(path(name))?;
    Ok(Status {
        st_dev: found.dev(),
        st_ino: found.ino(),
        st_mode: found.mode(),
        st_nlink: found.nlink(),
        st_uid: found.uid(),
        st_gid: found.gid(),
        st_rdev: found.rdev(),
        st_size: found.size() as i64,
        st_blksize: found.blksize() as i64,
        st_blocks: found.blocks() as i64,
        st_atime: found.atime(),
        st_mtime: found.mtime(),
        st_ctime: found.ctime(),
        ..Default::default()
    })
}

/// The permissions as `chmod` takes them.
pub fn symbolic(mode: u32, sticky: bool) -> String {
    let class = |who: char, shift: u32, special: u32, letters: [char; 2]| {
        let bits = mode >> shift;
        let mut text = format!("{who}=");
        text.extend((bits & 4 != 0).then_some('r'));
        text.extend((bits & 2 != 0).then_some('w'));
        let runs = bits & 1 != 0;
        text.extend(match mode & special != 0 {
            true => Some(letters[usize::from(!runs)]),
            false => runs.then_some('x'),
        });
        text
    };
    let sticky = if sticky { 0o1000 } else { 0 };
    [
        class('u', 6, 0o4000, ['s', 'S']),
        class('g', 3, 0o2000, ['s', 'S']),
        class('o', 0, sticky, ['t', 'T']),
    ]
    .join(",")
}

fn stat(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-lL] [-A aname] file";
    let (options, words) = options!(shell, args, b"A:F:lL", LINE);
    let array = value(&options, b'A').unwrap_or(b"STAT");
    if !shell.check_name("stat", array) {
        return Ok(1);
    }
    let Some(name) = words.first() else {
        return Ok(usage(shell, "stat", LINE));
    };
    let status = match status(name, has(&options, b'L')) {
        Ok(status) => status,
        Err(error) => return Ok(failed(shell, &[b"stat: ", name, b": cannot stat"], &error)),
    };
    let long = has(&options, b'l');
    let format = value(&options, b'F').filter(|format| !format.is_empty());
    let format = format.unwrap_or(b"%a %b %e %k:%M:%S %Z %Y");
    let time = |seconds: i64| {
        if long {
            shell.format_time(seconds, format)
        } else {
            seconds.to_string().into()
        }
    };
    let link = match std::fs::read_link(path(name)) {
        Ok(link) if status.is_symlink() => link.into_os_string().into_vec(),
        _ => name.clone(),
    };
    let permissions = if long {
        symbolic(status.st_mode, false)
    } else {
        format!("{:04o}", status.st_mode & 0o6777)
    };
    let kind = match status.st_mode & bu_sys::S_IFMT {
        bu_sys::S_IFDIR => "d",
        bu_sys::S_IFLNK => "l",
        bu_sys::S_IFIFO => "p",
        bu_sys::S_IFCHR => "c",
        bu_sys::S_IFBLK => "b",
        bu_sys::S_IFSOCK => "s",
        _ => "-",
    };
    // In the order in which the original lists them.
    let elements = vec![
        ("type", kind.into()),
        ("gid", status.st_gid.to_string().into()),
        ("atime", time(status.st_atime)),
        ("mtime", time(status.st_mtime)),
        ("ctime", time(status.st_ctime)),
        ("device", status.st_dev.to_string().into()),
        ("blocks", status.st_blocks.to_string().into()),
        ("perms", permissions.into()),
        ("inode", status.st_ino.to_string().into()),
        ("blksize", status.st_blksize.to_string().into()),
        ("uid", status.st_uid.to_string().into()),
        ("size", status.st_size.to_string().into()),
        ("nlink", status.st_nlink.to_string().into()),
        ("link", link),
        ("rdev", status.st_rdev.to_string().into()),
        ("name", name.clone()),
    ];
    if put_map(shell, "stat", array, elements)? {
        return Ok(0);
    }
    shell.error_about(&[b"stat: ", array].concat(), "cannot create variable");
    Ok(1)
}
