//! Errors that say what failed, such as "cannot open 'a' for reading: ...".
use super::*;
use bu_quote::Quoted;

/// The text is the whole message, with the name of the file. That of `io::Error::other(tr!(..))` is only
/// the reason.
#[derive(Debug)]
struct Said(Message);
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.lossy())
    }
}
impl std::error::Error for Said {}

/// The whole message of an error that has one. Its `Display` is only for programs that speak English.
pub fn message(error: &io::Error) -> Option<&Message> {
    Some(&error.get_ref()?.downcast_ref::<Said>()?.0)
}

pub(crate) fn said(kind: io::ErrorKind, text: Message) -> io::Error {
    io::Error::new(kind, Said(text))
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

/// The copy would go where a link leads that this command has made.
pub(crate) fn through_own(src: &Path, dst: &Path) -> io::Error {
    let (to, from) = (bu_quote::diagnostic(dst), bu_quote::diagnostic(src));
    let text = tr!("will not copy %s through just-created symlink %s", from, to);
    said(io::ErrorKind::AlreadyExists, text)
}

/// `what` is a message with the quoted name of `path`.
pub(crate) fn cannot(path: &Path, what: fn(Quoted) -> Message) -> impl FnOnce(io::Error) -> io::Error + '_ {
    move |error| failed(error, || what(bu_quote::diagnostic(path)))
}

pub(crate) fn stat(name: Quoted) -> Message {
    tr!("cannot stat %s", name)
}
pub(crate) fn access(name: Quoted) -> Message {
    tr!("cannot access %s", name)
}
pub(crate) fn remove(name: Quoted) -> Message {
    tr!("cannot remove %s", name)
}
pub(crate) fn back_up(name: Quoted) -> Message {
    tr!("cannot backup %s", name)
}
