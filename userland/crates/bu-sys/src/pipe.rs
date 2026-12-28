//! A pipe reader passed to the next child as a file operand.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder, File},
    io,
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

/// The operand name and the descriptor the next child must inherit.
/// Close the parent descriptor after spawn and keep the operand until
/// the input writer is closed and the child has exited.
pub struct PipeOperand {
    path: OsString,
    held: Option<OwnedFd>,
    #[cfg(target_os = "freebsd")]
    writer: Option<std::thread::JoinHandle<()>>,
}

impl PipeOperand {
    pub fn path(&self) -> &Path {
        Path::new(&self.path)
    }

    /// Let an early child exit reach the producer as EPIPE.
    pub fn close_parent(&mut self) {
        self.held = None;
    }
}

#[cfg(target_os = "freebsd")]
impl Drop for PipeOperand {
    fn drop(&mut self) {
        // On spawn failure we still own the watch pipe's write end.
        self.close_parent();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

impl AsRef<OsStr> for PipeOperand {
    fn as_ref(&self) -> &OsStr {
        &self.path
    }
}

/// Write as much as goes without a wait, though other programs share the descriptor and it waits
/// for them. `WouldBlock` says that nothing goes. None says that this system cannot do so with
/// this descriptor: some kernels cannot with a pipe, and none can with a terminal.
#[cfg(target_os = "linux")]
pub fn write_at_once(to: impl AsFd, bytes: &[u8]) -> Option<io::Result<usize>> {
    /// RWF_NOWAIT, and the offset that stands for the place of the descriptor (pwritev2(2)).
    const NO_WAIT: usize = 8;
    const HERE: usize = usize::MAX;
    const ENOSYS: i32 = 38;
    const EOPNOTSUPP: i32 = 95;
    let vector = [bytes.as_ptr().addr(), bytes.len()];
    let fd = to.as_fd().as_raw_fd() as usize;
    let args = [fd, vector.as_ptr().expose_provenance(), 1, HERE, 0, NO_WAIT];
    // SAFETY: the kernel only reads the one vector, which has the start and the size of `bytes`,
    // and both live until the call returns.
    let done = unsafe { crate::calls::call(crate::calls::number::PWRITEV2, args) };
    match done {
        Err(e) if matches!(e.raw_os_error(), Some(ENOSYS | EOPNOTSUPP)) => None,
        done => Some(done),
    }
}
#[cfg(not(target_os = "linux"))]
pub fn write_at_once(_: impl AsFd, _: &[u8]) -> Option<io::Result<usize>> {
    None
}

/// The name of an open descriptor, if the host provides one.
pub fn descriptor_path(fd: i32) -> Option<String> {
    let path = format!("/dev/fd/{fd}");
    // FreeBSD fd(4): without fdescfs(4) mounted on /dev/fd, devfs(4)
    // provides only descriptors 0 to 2.
    if cfg!(target_os = "freebsd") && !Path::new(&path).exists() {
        return None;
    }
    Some(path)
}

/// Make a pipe reader available as a file operand in the next child.
/// The operand is the descriptor's name. On FreeBSD without one, it is
/// a named pipe in a private directory, fed from the pipe by a thread.
pub fn inherit_pipe(reader: io::PipeReader) -> io::Result<PipeOperand> {
    let fd = reader.as_raw_fd();
    match descriptor_path(fd) {
        Some(path) => {
            crate::launch::inherit(fd, false)?;
            Ok(PipeOperand {
                path: path.into(),
                held: Some(reader.into()),
                #[cfg(target_os = "freebsd")]
                writer: None,
            })
        }
        #[cfg(target_os = "freebsd")]
        None => fifo::bridge(reader),
        #[cfg(not(target_os = "freebsd"))]
        None => unreachable!("only FreeBSD omits descriptor names"),
    }
}

/// A named pipe for the commands that write or read it, where the host has no
/// names for descriptors. The process that made it removes it in the end.
pub struct NamedPipe {
    path: PathBuf,
    owner: u32,
}

impl NamedPipe {
    pub fn new() -> io::Result<Self> {
        let path = private_directory()?.join("pipe");
        // mkfifo(2), through make_node.
        if let Err(error) = crate::make_node(&path, crate::S_IFIFO | 0o600, 0) {
            remove(&path);
            return Err(error);
        }
        let owner = std::process::id();
        Ok(Self { path, owner })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Leave the end of it to this process, a copy of `parent`, if that made it.
    pub fn adopt(&mut self, parent: u32) {
        if self.owner == parent {
            self.owner = std::process::id();
        }
    }

    /// Whether this process made it, and not one that this is a copy of.
    pub fn is_own(&self) -> bool {
        self.owner == std::process::id()
    }
}

impl Drop for NamedPipe {
    fn drop(&mut self) {
        if !self.is_own() {
            return;
        }
        // If no command opened its end, the process at the other end still
        // waits in open(2). With both ends open here it goes on, and it finds
        // nobody when they close. The name goes first, so none comes later.
        let mut both = File::options();
        both.read(true).write(true);
        both.custom_flags(crate::OpenFlags::NONBLOCK as i32);
        let both = both.open(&self.path);
        remove(&self.path);
        drop(both);
    }
}

fn private_directory() -> io::Result<PathBuf> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let base = std::env::temp_dir();
    let mut attempts = 0;
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = base.join(format!("bu-pipe-{}-{n}", std::process::id()));
        // mkdir(2) fails on an existing name, including a symbolic link.
        match DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => {
                // chmod(2) sets the mode the umask may have reduced.
                fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
                return Ok(dir);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempts < 64 => {
                attempts += 1
            }
            Err(e) => return Err(e),
        }
    }
}

fn remove(fifo: &Path) {
    let _ = fs::remove_file(fifo);
    if let Some(dir) = fifo.parent() {
        let _ = fs::remove_dir(dir);
    }
}

#[cfg(target_os = "freebsd")]
mod fifo {
    use super::{private_directory, remove, PipeOperand};
    use std::{
        fs::File,
        io,
        os::fd::AsRawFd,
        path::Path,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread,
    };

    /// Release the writer thread from open when the child is gone without
    /// opening the operand. A blocking read-only open pairs with the
    /// waiting writer. After the writer removes the name it fails with ENOENT.
    fn release(gone: &AtomicBool, fifo: &Path) {
        gone.store(true, Ordering::Release);
        let _ = File::open(fifo);
    }

    /// Copy the pipe into a named pipe that the child opens by name.
    pub(super) fn bridge(mut reader: io::PipeReader) -> io::Result<PipeOperand> {
        let fifo = private_directory()?.join("pipe");
        // mkfifo(2), through make_node.
        if let Err(e) = crate::make_node(&fifo, crate::S_IFIFO | 0o600, 0) {
            remove(&fifo);
            return Err(e);
        }
        let gone = Arc::new(AtomicBool::new(false));
        let (name, flag) = (fifo.clone(), gone.clone());
        let writer = thread::Builder::new().spawn(move || {
            // open(2): with O_NONBLOCK clear, a write-only open of a FIFO
            // waits until a reader opens it.
            let out = File::options().write(true).open(&name);
            remove(&name);
            if let (Ok(mut out), false) = (out, flag.load(Ordering::Acquire)) {
                // A reader that closes early ends the copy with EPIPE, and
                // dropping `reader` then passes EPIPE to the pipe's writer.
                let _ = io::copy(&mut reader, &mut out);
            }
        });
        let writer = writer.inspect_err(|_| remove(&fifo))?;
        // The next child holds the only write end, so end of file on
        // `watch` means the child has exited or closed it.
        let watched = io::pipe().and_then(|(mut watch, held)| {
            crate::launch::inherit(held.as_raw_fd(), false)?;
            let (name, flag) = (fifo.clone(), gone.clone());
            thread::Builder::new().spawn(move || {
                let _ = io::copy(&mut watch, &mut io::sink());
                release(&flag, &name);
            })?;
            Ok(held)
        });
        match watched {
            Ok(held) => Ok(PipeOperand {
                path: fifo.into_os_string(),
                held: Some(held.into()),
                writer: Some(writer),
            }),
            Err(e) => {
                release(&gone, &fifo);
                let _ = writer.join();
                Err(e)
            }
        }
    }
}
