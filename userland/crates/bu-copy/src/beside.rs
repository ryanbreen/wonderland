//! What takes the place of an old file. It is made beside that file, and gets its name when it is
//! there as a whole. So a link that cannot be made, a full disk, or a signal leaves the old file.
use super::*;

pub(super) struct Beside {
    pub path: PathBuf,
    /// Whether -v says that the old file is removed.
    removes: bool,
    /// Whether -v has named the copy by the time that the old file turns out to be in the way.
    begun: bool,
    /// The new file is there, with its contents.
    pub complete: Cell<bool>,
    /// Nothing in this directory can be replaced.
    closed: Cell<bool>,
    /// A signal waits until the new file has its name or is gone.
    caught: Option<caught::Caught>,
}

impl Beside {
    pub fn check(&self) -> io::Result<()> {
        self.caught.as_ref().map_or(Ok(()), |caught| caught.check())
    }
}

impl Engine {
    /// Choose the name for what is to replace the file at `dst`.
    pub(super) fn beside(
        &self,
        dst: &Path,
        removes: bool,
        begun: bool,
        contents: bool,
    ) -> io::Result<Beside> {
        let number = std::process::id();
        let names = (0..).map(|n| match n {
            0 => format!(".bu-copy-{number}"),
            n => format!(".bu-copy-{number}-{n}"),
        });
        // One that was killed outright can have left a name with the same number.
        let mut paths = names.map(|name| dst.with_file_name(name));
        let path = loop {
            let path = paths.next().unwrap_or_default();
            if backup::status(&self.at(&path))?.is_none() {
                break path;
            }
        };
        let caught = match contents {
            true => Some(caught::Caught::new()?),
            false => None,
        };
        let shown = self.name(dst).into_owned();
        self.beside.replace(Some((path.clone(), shown)));
        Ok(Beside {
            path,
            removes,
            begun,
            complete: Cell::new(false),
            closed: Cell::new(false),
            caught,
        })
    }

    /// The error of what could not be made there. Where the directory lets nobody make or remove
    /// a file, the old one cannot go.
    pub(super) fn hindered(&self, new: &Beside, dst: &Path, e: io::Error) -> io::Error {
        const EACCES: i32 = 13;
        const EROFS: i32 = 30;
        if new.removes && matches!(e.raw_os_error(), Some(EACCES | EROFS)) {
            new.closed.set(true);
            return failed(e, || format!("cannot remove {}", self.shown(dst)));
        }
        e
    }

    /// Give what was made its name, or remove it if it is not whole.
    pub(super) fn publish(
        &self,
        new: Beside,
        dst: &Path,
        made: io::Result<()>,
        refused: impl Fn(io::Error) -> io::Error,
        begin: impl Fn(),
    ) -> io::Result<()> {
        // Whatever ends with an error leaves the old file, also if only an attribute is missing.
        let whole = new.complete.get() && made.is_ok();
        let result = match whole {
            true => self.at(&new.path).rename(&self.at(dst)).map_err(|e| {
                new.closed.set(new.removes);
                match new.removes {
                    true => failed(e, || format!("cannot remove {}", self.shown(dst))),
                    false => refused(e),
                }
            }),
            false => Ok(()),
        };
        self.beside.take();
        let placed = whole && result.is_ok();
        self.replaced.set(placed);
        let exists = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
        let taken = !new.complete.get() && made.as_ref().is_err_and(exists);
        // rename(2) leaves two names of one file as they are, which a link can have.
        let twice = placed && new.caught.is_none();
        if (!placed && !taken) || twice {
            let _ = self.at(&new.path).remove(false);
        }
        if placed && new.removes {
            self.removed(dst);
        }
        if !new.begun && !new.closed.get() {
            begin();
        }
        result.and(made)
    }
}
