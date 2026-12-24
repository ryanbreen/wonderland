//! -e and +e: file systems that may not answer. Nothing asks for the attributes of a file on
//! one, so what shows of it is only what proc(5) says.
use crate::{names::mounts, options::refuse};
use bu_holds::{escaped, File};
use bu_proc::Proc;
use std::{
    ffi::OsStr,
    io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Spared(Vec<(PathBuf, char)>);
impl Spared {
    pub fn add(&mut self, p: &Proc, raw: &[u8], sign: char) -> io::Result<()> {
        let shown = String::from_utf8_lossy(&escaped(raw)).into_owned();
        if !raw.starts_with(b"/") {
            return refuse(format!(
                "-e not followed by a file system path: \"{shown}\""
            ));
        }
        if p.native() {
            return refuse("-e is not supported on this system");
        }
        let path = Path::new(OsStr::from_bytes(raw));
        if !mounts(p)?.iter().any(|m| Path::new(&m.target) == path) {
            return refuse(format!("\"-e {shown}\" is not a mounted file system."));
        }
        // Components leave out a slash at the end.
        self.0.push((path.components().collect(), sign));
        Ok(())
    }
    /// The option that spares a path: the last one that is above it.
    pub fn by(&self, path: &Path) -> Option<(&Path, char)> {
        let found = self.0.iter().rev().find(|(dir, _)| path.starts_with(dir));
        found.map(|(dir, sign)| (dir.as_path(), *sign))
    }
    /// Mark a file that nothing was asked about. Returns what its name gains.
    pub fn mark(&self, file: &mut File) -> Option<Vec<u8>> {
        let (dir, sign) = self.by(&file.path)?;
        file.kind = match file.fd.as_str() {
            "cwd" => "UNKNcwd",
            "rtd" => "UNKNrtd",
            "txt" => "UNKNtxt",
            "mem" => "UNKNmem",
            "DEL" => "UNKNdel",
            _ => "UNKNfd",
        };
        if file.kind == "UNKNfd" {
            // The access mode and the inode are left out, as in other versions.
            file.fd
                .truncate(file.fd.trim_end_matches(['r', 'w', 'u']).len());
            file.inode = None;
        }
        let dir = escaped(dir.as_os_str().as_bytes());
        Some([format!(" ({sign}e ").as_bytes(), &dir, b")"].concat())
    }
}
