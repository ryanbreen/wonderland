//! --verify: what would go wrong with the mounts that a table asks for.
use crate::{is_pseudo, options};
use bu_mount::Mount;
use bu_probe::{image, tags};
use bu_table::escape;
use std::{
    borrow::Cow,
    collections::HashMap,
    ffi::OsStr,
    fmt::Display,
    fs, io,
    io::Write,
    os::unix::{ffi::OsStrExt, fs::FileTypeExt},
    path::{Path, PathBuf},
};

/// Types that a server keeps the files of.
const NETWORK: &str = "9p 9pfs afs cifs fuse.curlftpfs fuse.sshfs glusterfs ncpfs nfs nfs3 nfs4 \
    smb3 smbfs";

#[derive(Default)]
pub struct Report {
    pub parse_errors: usize,
    pub errors: usize,
    pub warnings: usize,
    pub verbose: bool,
    /// Whether -C leaves the links in paths alone.
    pub as_written: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Level {
    Error,
    Warning,
    Note,
}
use Level::{Error, Note, Warning};

/// The lines of one entry. The first one brings the mount point with it.
struct Entry<'a> {
    report: &'a mut Report,
    out: &'a mut dyn Write,
    mount: &'a Mount,
    named: bool,
}

impl Entry<'_> {
    /// The parts of a message are bytes, because names need not be UTF-8.
    fn say(&mut self, level: Level, parts: &[&[u8]]) -> io::Result<()> {
        let mark = match level {
            Error => "E",
            Warning => "W",
            Note => " ",
        };
        match level {
            Error => self.report.errors += 1,
            Warning => self.report.warnings += 1,
            Note if !self.report.verbose => return Ok(()),
            Note => {}
        }
        if !std::mem::replace(&mut self.named, true) {
            let target = escape(self.mount.target.as_bytes(), b"");
            self.out.write_all(&[&target[..], b"\n"].concat())?;
        }
        write!(self.out, "   [{mark}] ")?;
        self.out.write_all(&escape(&parts.concat(), b""))?;
        self.out.write_all(b"\n")
    }
}

fn plural(count: usize, what: impl Display) -> String {
    format!("{count} {what}{}", if count == 1 { "" } else { "s" })
}

impl Report {
    /// Check the rows. `whole` says that they are the whole table, whose entries can then
    /// be compared with one another.
    pub fn check(
        &mut self,
        mounts: &[Mount],
        rows: &[usize],
        whole: bool,
        out: &mut dyn Write,
    ) -> io::Result<()> {
        let kernel = fs::read_to_string("/proc/filesystems").unwrap_or_default();
        let kernel: Vec<_> = kernel
            .lines()
            .filter_map(|line| line.split_whitespace().next_back())
            .collect();
        // The kernel's table can be another namespace's, so its names stay as they are.
        let as_written = self.as_written;
        let real = |m: &Mount| match m.id {
            None if !as_written => fs::canonicalize(&m.target).ok(),
            _ => None,
        };
        let real = |m: &Mount| real(m).unwrap_or_else(|| m.target.clone().into());
        let mut places = HashMap::<PathBuf, Vec<usize>>::new();
        if whole {
            for (i, m) in mounts.iter().enumerate() {
                places.entry(real(m)).or_default().push(i);
            }
        }
        for &row in rows {
            let mount = &mounts[row];
            let mut entry = Entry {
                report: self,
                out,
                mount,
                named: false,
            };
            if whole {
                entry.order(row, &real(mount), &places)?;
            }
            if mount.kind != "swap" {
                entry.target()?;
                entry.options()?;
            }
            if let Some(source) = entry.source()? {
                entry.kind(&source, &kernel)?;
            }
            entry.pass()?;
        }
        Ok(())
    }

    /// The last line. Problems are counted on standard error.
    pub fn finish(&self, out: &mut dyn Write) -> io::Result<bool> {
        if self.parse_errors + self.errors + self.warnings == 0 {
            out.write_all(b"Success, no errors or warnings detected\n")?;
            return Ok(true);
        }
        out.flush()?;
        let counts = [
            plural(self.parse_errors, "parse error"),
            plural(self.errors, "error"),
            plural(self.warnings, "warning"),
        ];
        let _ = writeln!(io::stderr(), "\n{}", counts.join(", "));
        Ok(self.parse_errors + self.errors == 0)
    }
}

impl Entry<'_> {
    fn has(&self, names: &[&str]) -> bool {
        let mut options = self.mount.options.as_bytes().split(|&b| b == b',');
        options.any(|option| names.iter().any(|name| name.as_bytes() == option))
    }

    /// Later entries for the same directory cover this one, and those for one above it hide
    /// it.
    fn order(
        &mut self,
        row: usize,
        real: &Path,
        places: &HashMap<PathBuf, Vec<usize>>,
    ) -> io::Result<()> {
        let mut later: Vec<(usize, &Path)> = Vec::new();
        for place in real.ancestors() {
            if place == real || place != Path::new("/") {
                let rows = places.get(place).into_iter().flatten();
                later.extend(rows.filter(|&&i| i > row).map(|&i| (i, place)));
            }
        }
        later.sort_unstable();
        for (_, place) in later {
            if place == real {
                self.say(Warning, &[b"target specified more than once"])?;
            } else {
                let place = place.as_os_str().as_bytes();
                let real = real.as_os_str().as_bytes();
                self.say(
                    Error,
                    &[b"wrong order: ", real, b" specified before ", place],
                )?;
            }
        }
        Ok(())
    }

    fn target(&mut self) -> io::Result<()> {
        if self.mount.id.is_some() {
            return self.say(Note, &[b"target exists"]);
        }
        let target = Path::new(&self.mount.target);
        let real = match fs::canonicalize(target) {
            Ok(real) => real,
            Err(e) => {
                let why = bu_diag::file_error(&e);
                return if self.has(&["noauto"]) {
                    self.say(Warning, &[b"unreachable target: ", why.as_bytes()])
                } else {
                    let what = b"unreachable on boot required target: ";
                    self.say(Error, &[what, why.as_bytes()])
                };
            }
        };
        if real.as_os_str() != self.mount.target && !self.report.as_written {
            let real = real.as_os_str().as_bytes();
            self.say(Warning, &[b"non-canonical target path (real: ", real, b")"])?;
        }
        // A bind mount puts a directory on a directory, or a file on a file.
        let source = Path::new(&self.mount.source);
        let source = source.is_absolute().then(|| fs::metadata(source).ok());
        let source = source.flatten().map(|found| found.is_dir());
        let bind = self.has(&["bind", "rbind"]);
        match (real.is_dir(), source) {
            (true, Some(false)) if bind || self.has(&["move"]) => {
                self.say(Error, &[b"target is a directory, and the source is not"])
            }
            (false, source) if !bind || source == Some(true) => {
                self.say(Error, &[b"target is not a directory"])
            }
            _ => self.say(Note, &[b"target exists"]),
        }
    }

    fn options(&mut self) -> io::Result<()> {
        let all = self.mount.options.as_bytes();
        for (what, some) in [
            ("VFS", options::vfs(all)),
            ("FS", options::fs(all)),
            ("userspace", options::user(all)),
        ] {
            if !some.is_empty() {
                self.say(Note, &[what.as_bytes(), b" options: ", &some])?;
            }
        }
        Ok(())
    }

    fn unchecked(&self) -> bool {
        let network = NETWORK
            .split_whitespace()
            .any(|name| self.mount.kind == name);
        network || is_pseudo(&self.mount.kind)
    }

    /// The device or file to mount, if the entry's source leads to one.
    fn source(&mut self) -> io::Result<Option<Cow<'static, Path>>> {
        let given = &self.mount.source;
        let mut path = PathBuf::from(given);
        let tag = tags::split(given).filter(|(_, value)| !value.is_empty());
        if let Some((name, value)) = tag {
            let shown = [name.as_bytes(), b"=", value].concat();
            let Some(device) = tags::device(given) else {
                if self.has(&["noauto"]) {
                    self.say(Warning, &[b"unreachable: ", &shown])?;
                } else {
                    self.say(Error, &[b"unreachable on boot required source: ", &shown])?;
                }
                return Ok(None);
            };
            let to = device.as_os_str().as_bytes();
            self.say(Note, &[&shown, b" translated to ", to])?;
            path = device;
        } else if tags::split(given).is_none() && is_tag(given) {
            self.say(Error, &[b"unsupported source tag: ", given.as_bytes()])?;
            return Ok(Some(path.into()));
        }
        let shown = path.as_os_str().as_bytes().to_vec();
        if self.unchecked() {
            self.say(Note, &[b"do not check ", &shown, b" source (pseudo/net)"])?;
            return Ok(Some(path.into()));
        }
        let bind = self.has(&["bind", "rbind", "move"]);
        match fs::metadata(&path).map(|found| found.file_type()) {
            Err(e) => {
                let why = bu_diag::file_error(&e);
                let why = why.as_bytes();
                self.say(Warning, &[b"unreachable source: ", &shown, b": ", why])
            }
            Ok(found) if bind || found.is_block_device() => {
                self.say(Note, &[b"source ", &shown, b" exists"])
            }
            Ok(found) if found.is_file() || found.is_dir() => {
                let what = b" is a directory or regular file";
                self.say(Warning, &[b"non-bind mount source ", &shown, what])
            }
            Ok(_) => self.say(Warning, &[b"source ", &shown, b" is not a block device"]),
        }?;
        Ok(Some(path.into()))
    }

    fn kind(&mut self, source: &Path, kernel: &[&str]) -> io::Result<()> {
        if self.unchecked() {
            let source = source.as_os_str().as_bytes();
            return self.say(Note, &[b"do not check ", source, b" FS type (pseudo/net)"]);
        }
        let mount = self.mount;
        let kind = mount.kind.as_bytes();
        let any = kind == b"auto";
        let known = |list: &OsStr| {
            kernel.is_empty()
                || list == "swap"
                || kernel
                    .iter()
                    .any(|name| bu_mount::matches(list, OsStr::new(name)))
        };
        let unsupported = b" seems unsupported by the current kernel";
        if !any && !known(&mount.kind) {
            self.say(Warning, &[kind, unsupported])?;
        }
        let found = image(source, false).and_then(|mut file| bu_probe::identify(&mut file));
        let found = found.map(|all| all.into_iter().find(|s| !s.partition));
        let on_disk = match found {
            Ok(Some(signature)) => signature.kind,
            Ok(None) | Err(_) => {
                let why = found.err().map(|e| match e.kind() {
                    io::ErrorKind::InvalidInput => "Invalid argument".into(),
                    _ => bu_diag::file_error(&e),
                });
                let why = why.unwrap_or("reason unknown".into());
                let what = b"cannot detect on-disk filesystem type (";
                let level = if any { Error } else { Warning };
                return self.say(level, &[what, why.as_bytes(), b")"]);
            }
        };
        let on_disk_name = on_disk.as_bytes();
        if !any && !kind.split(|&b| b == b',').any(|kind| kind == on_disk_name) {
            self.say(
                Warning,
                &[kind, b" does not match with on-disk ", on_disk_name],
            )
        } else if !known(OsStr::new(on_disk)) {
            self.say(Warning, &[b"on-disk ", on_disk_name, unsupported])
        } else {
            self.say(Note, &[b"FS type is ", on_disk_name])
        }
    }

    /// fsck(8) looks at the root first. These two types have nothing for it to do.
    fn pass(&mut self) -> io::Result<()> {
        let m = self.mount;
        if m.target != "/" || m.pass == 1 || m.kind == "btrfs" || m.kind == "xfs" {
            return Ok(());
        }
        let current = format!("recommended root FS passno is 1 (current is {})", m.pass);
        self.say(Warning, &[current.as_bytes()])
    }
}

/// Whether a source looks like NAME=VALUE. The path of a file or of a server's directory
/// may have an equals sign too.
fn is_tag(source: &OsStr) -> bool {
    let bytes = source.as_bytes();
    let name = bytes.iter().position(|&b| b == b'=').map(|at| &bytes[..at]);
    name.is_some_and(|name| !name.iter().any(|b| b"/:\"".contains(b)))
}
