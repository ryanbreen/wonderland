//! Errors that say what failed, such as "cannot open 'a' for reading: ...".
use super::*;

pub use bu_messages::carried as message;

/// `text` is the whole message.
pub(crate) fn said(kind: io::ErrorKind, text: Message) -> io::Error {
    io::Error::new(kind, text)
}

/// Add what failed, unless the error says it already.
pub(crate) fn failed(error: io::Error, what: impl FnOnce() -> Message) -> io::Error {
    let refused = error.get_ref().is_some_and(|inner| inner.is::<OwnershipError>());
    if refused || message(&error).is_some() {
        return error;
    }
    said(error.kind(), text!("%s: %s", what(), error))
}

pub(crate) fn just_created(src: &Path, dst: &Path) -> io::Error {
    let (to, from) = (bu_quote::diagnostic(dst), bu_quote::diagnostic(src));
    let text = tr!("will not overwrite just-created %s with %s", to, from);
    said(io::ErrorKind::AlreadyExists, text)
}

/// `what` is a message with the quoted name of `path`.
pub(crate) fn cannot(path: &Path, what: fn(String) -> Message) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |error| failed(error, || what(bu_quote::diagnostic(path)))
}

pub(crate) fn stat(name: String) -> Message {
    tr!("cannot stat %s", name)
}
pub(crate) fn access(name: String) -> Message {
    tr!("cannot access %s", name)
}
pub(crate) fn remove(name: String) -> Message {
    tr!("cannot remove %s", name)
}
pub(crate) fn back_up(name: String) -> Message {
    tr!("cannot backup %s", name)
}
