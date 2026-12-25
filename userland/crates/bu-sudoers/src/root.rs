//! Paths as a program in another root directory sees them, for CHROOT and
//! `runchroot`.
use std::{
    ffi::OsString,
    fs, io,
    path::{Component, Path, PathBuf},
};

/// The links that one path may go through, as in the system.
const LINKS: usize = 40;

/// The way from outside to an absolute path below a root directory.
pub fn outside(root: &Path, path: &Path) -> PathBuf {
    root.join(path.strip_prefix("/").unwrap_or(path))
}

/// An absolute path without symbolic links, `.`, and `..`. A link to an absolute
/// path starts at the root directory again, and no `..` leads out of it.
pub fn canonical(root: &Path, path: &Path) -> io::Result<PathBuf> {
    if root == Path::new("/") {
        return fs::canonicalize(path);
    }
    let mut done = PathBuf::from("/");
    let mut left: Vec<OsString> = Vec::new();
    let push = |left: &mut Vec<OsString>, path: &Path| {
        let parts = path.components().rev();
        left.extend(parts.map(|part| part.as_os_str().to_owned()));
    };
    push(&mut left, path);
    let mut links = 0;
    while let Some(part) = left.pop() {
        match Path::new(&part).components().next() {
            Some(Component::RootDir) => done = PathBuf::from("/"),
            Some(Component::ParentDir) => {
                done.pop();
            }
            Some(Component::Normal(name)) => {
                let next = done.join(name);
                let meta = fs::symlink_metadata(outside(root, &next))?;
                if meta.is_symlink() {
                    links += 1;
                    if links > LINKS {
                        return Err(io::Error::from_raw_os_error(bu_sys::errno::ELOOP));
                    }
                    push(&mut left, &fs::read_link(outside(root, &next))?);
                } else if !meta.is_dir() && !left.is_empty() {
                    return Err(io::ErrorKind::NotADirectory.into());
                } else {
                    done = next;
                }
            }
            _ => {}
        }
    }
    Ok(done)
}

#[test]
fn links_stay_below_their_root() {
    use std::os::unix::fs::symlink;
    let base = std::env::temp_dir().join(format!("sudoers-root-{}", std::process::id()));
    let base = {
        fs::create_dir_all(base.join("jail/usr/bin")).unwrap();
        fs::canonicalize(&base).unwrap()
    };
    let jail = base.join("jail");
    fs::write(jail.join("usr/bin/id"), "").unwrap();
    fs::write(base.join("secret"), "").unwrap();
    symlink("usr/bin", jail.join("bin")).unwrap();
    symlink("/usr/bin/id", jail.join("absolute")).unwrap();
    symlink("../../../../usr/bin/id", jail.join("usr/bin/up")).unwrap();
    symlink("../secret", jail.join("out")).unwrap();
    symlink("loop", jail.join("loop")).unwrap();
    let find = |path: &str| canonical(&jail, Path::new(path)).ok();
    let id = Some(PathBuf::from("/usr/bin/id"));
    for path in ["/bin/id", "/absolute", "/usr/bin/up", "/../bin/./id"] {
        assert_eq!(find(path), id, "{path}");
    }
    for path in ["/out", "/loop", "/bin/id/", "/bin/id/x", "/usr/bin/none"] {
        // A slash at the end of a file is no part of the path.
        let wanted = id.clone().filter(|_| path == "/bin/id/");
        assert_eq!(find(path), wanted, "{path}");
    }
    assert_eq!(find("/"), Some(PathBuf::from("/")));
    fs::remove_dir_all(&base).unwrap();
}
