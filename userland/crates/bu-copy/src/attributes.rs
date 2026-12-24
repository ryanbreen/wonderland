//! Extended attributes (xattr(7)) of a copy.
use super::*;
use bu_sys::xattr::path as xattr;

/// What to do about an attribute that the copy cannot keep.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub enum Xattr {
    /// Copy none.
    #[default]
    No,
    /// Say nothing (`cp -a`).
    Silent,
    /// Say so, unless the file system has no attributes (`--preserve=all`).
    Tolerant,
    /// Say so always, since the source is about to go (`mv`).
    Moving,
    /// Say so, and fail (`--preserve=xattr`).
    Required,
}

/// A buffer that the call fills, made larger while the call answers ERANGE.
fn filled(mut call: impl FnMut(&mut [u8]) -> io::Result<usize>) -> io::Result<Vec<u8>> {
    let mut buf = vec![0; 1 << 12];
    loop {
        match call(&mut buf) {
            Ok(len) => {
                buf.truncate(len);
                return Ok(buf);
            }
            Err(e) if e.raw_os_error() == Some(34) && buf.len() < 1 << 30 => {
                buf.resize(buf.len() * 8, 0)
            }
            Err(e) => return Err(e),
        }
    }
}

/// ENOTSUP: this kind of file, or its file system, has no attributes.
fn unsupported(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::Unsupported || matches!(e.raw_os_error(), Some(95 | 45))
}

impl Engine {
    /// Copy every attribute but those that carry the mode and the access
    /// lists, which go with the mode.
    pub(super) fn copy_xattrs(&self, src: &Path, dst: &Path, m: &Metadata) {
        let policy = self.options.preserve.xattr;
        // FreeBSD opens the file, which would wait on a FIFO.
        let opens = cfg!(target_os = "freebsd") && !m.is_file() && !m.is_dir();
        if policy == Xattr::No || opens {
            return;
        }
        let link = m.is_symlink();
        let names = match filled(|buf| xattr::list(src, link, buf)) {
            Ok(names) => names,
            Err(e) if unsupported(&e) => return,
            Err(e) => {
                let name = bu_quote::diagnostic(src);
                return self.lost(&e, format!("listing attributes of {name}"));
            }
        };
        for name in names.split(|&b| b == 0) {
            if name.is_empty() || name.starts_with(b"system.") {
                continue;
            }
            let result = match filled(|buf| xattr::get(src, link, name, buf)) {
                Ok(value) => xattr::set(dst, link, name, &value),
                Err(e) => Err(e),
            };
            if let Err(e) = result {
                let to = self.shown(dst);
                if unsupported(&e) {
                    return self.lost(&e, format!("setting attributes for {to}"));
                }
                let name = bu_quote::diagnostic(std::ffi::OsStr::from_bytes(name));
                self.lost(&e, format!("setting attribute {name} for {to}"));
            }
        }
    }

    fn lost(&self, e: &io::Error, what: String) {
        let policy = self.options.preserve.xattr;
        if policy == Xattr::Silent || policy == Xattr::Tolerant && unsupported(e) {
            return;
        }
        (self.options.warn)(&format!("{what}: {}", bu_diag::file_error(e)));
        if policy == Xattr::Required {
            self.incomplete.set(true);
        }
    }
}
