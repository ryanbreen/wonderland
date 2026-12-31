//! A socket in a file, at which nobody but the user can knock.
use bu_sys::socket;
use std::{
    fs, io,
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{absolute, Path, PathBuf},
};

/// A socket that listens. Its file goes away with this.
pub struct Door {
    socket: UnixListener,
    path: PathBuf,
    /// Its device and its number there, by which it is known again.
    own: Option<(u64, u64)>,
}
/// The device of a socket's file, and its number there.
pub fn number_of(path: &Path) -> Option<(u64, u64)> {
    let status = path.symlink_metadata().ok()?;
    let socket = status.file_type().is_socket();
    socket.then(|| (status.dev(), status.ino()))
}
/// Whether the user, or root, is at the other end.
pub fn is_own(socket: &UnixStream) -> bool {
    let user = socket::peer_user(socket.as_fd());
    user.is_ok_and(|user| [0, bu_sys::user_ids().0].contains(&user))
}
impl Door {
    /// Listen at a path where no file is. The socket gets its name when it already listens:
    /// whoever finds one that does not would take it for a leftover.
    pub fn listen(path: &Path) -> io::Result<Self> {
        let own = socket::create_local()?;
        // A path of a socket is short, and this is shorter than most of the names.
        let random = u32::from_ne_bytes(bu_cipher::random()?);
        let first = path.with_file_name(format!(".{random:08x}"));
        socket::bind_local(own.as_fd(), &first)?;
        // Nobody can knock before it listens, and it does not until it is the user's alone.
        let named = fs::set_permissions(&first, fs::Permissions::from_mode(0o600))
            .and_then(|()| socket::set_listening(own.as_fd(), 128))
            // Unlike a new name, a second one never takes the place of a file.
            .and_then(|()| fs::hard_link(&first, path));
        let _ = fs::remove_file(&first);
        named?;
        let socket = UnixListener::from(own);
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            // The user of this can change its folder.
            path: absolute(path).unwrap_or_else(|_| path.to_owned()),
            own: number_of(path),
        })
    }
    /// A socket that listens already, whose file is someone else's.
    pub fn given(socket: OwnedFd) -> io::Result<Self> {
        let socket = UnixListener::from(socket);
        // This is an error for what is no socket.
        socket.local_addr()?;
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            path: PathBuf::new(),
            own: None,
        })
    }
    /// The next one who wants in, or None for someone who is another user.
    pub fn next(&self) -> io::Result<Option<UnixStream>> {
        let (socket, _) = self.socket.accept()?;
        Ok(Some(socket).filter(is_own))
    }
    /// The socket belongs to another process of ours.
    pub fn forget(&mut self) {
        self.own = None;
    }
}
impl AsFd for Door {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
impl Drop for Door {
    fn drop(&mut self) {
        if self.own.is_some() && number_of(&self.path) == self.own {
            let _ = fs::remove_file(&self.path);
        }
    }
}
