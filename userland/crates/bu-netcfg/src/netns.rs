//! Named network namespaces: ip-netns(8). A namespace has a name while a file
//! under /run/netns is bound to it.
use crate::{refuse, Net, Result};
use bu_diag::file_error;
use bu_sys::namespace;
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

pub const DIRECTORY: &str = "/run/netns";

/// The file that gives a namespace its name. It is never a path of its own.
pub fn file(name: &[u8]) -> PathBuf {
    let path = [DIRECTORY.as_bytes(), b"/", name].concat();
    std::ffi::OsString::from_vec(path).into()
}
/// Where to find a file of the system: a fixture has its own ones.
pub fn under(net: &Net, path: &Path) -> PathBuf {
    net.root.join(path.strip_prefix("/").unwrap_or(path))
}
/// Move this thread to a named network namespace: setns(2). A failure exits
/// with `status`. A fixture has none to move to.
pub fn enter(net: &Net, name: &[u8], status: u8) -> Result<()> {
    let failed = |what: &[u8], end: &[u8], e: &std::io::Error| {
        let why = file_error(e);
        refuse(
            [
                what,
                b" network namespace \"",
                name,
                end,
                why.as_bytes(),
                b"\n",
            ]
            .concat(),
            status,
        )
    };
    let opened = std::fs::File::open(under(net, &file(name)))
        .map_err(|e| failed(b"Cannot open", b"\": ", &e))?;
    if net.fixture() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    namespace::setns(opened.as_fd(), namespace::NEWNET)
        .map_err(|e| failed(b"setting the", b"\" failed: ", &e))
}
