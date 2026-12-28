//! Errors that say what failed, such as "cannot open 'a' for reading: ...".
use super::*;

/// The text is the whole message.
#[derive(Debug)]
struct Said(String);
impl std::fmt::Display for Said {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for Said {}

/// The whole message of an error that has one.
pub fn message(error: &io::Error) -> Option<&str> {
    Some(&error.get_ref()?.downcast_ref::<Said>()?.0)
}

pub(crate) fn said(kind: io::ErrorKind, text: String) -> io::Error {
    io::Error::new(kind, Said(text))
}

/// Add what failed, unless the error says it already.
pub(crate) fn failed(error: io::Error, what: impl FnOnce() -> String) -> io::Error {
    let known = |e: &io::Error| {
        let inner = e.get_ref();
        inner.is_some_and(|inner| inner.is::<Said>() || inner.is::<OwnershipError>())
    };
    if known(&error) {
        return error;
    }
    let text = format!("{}: {}", what(), bu_diag::file_error(&error));
    said(error.kind(), text)
}

pub(crate) fn just_created(src: &Path, dst: &Path) -> io::Error {
    let (to, from) = (bu_quote::diagnostic(dst), bu_quote::diagnostic(src));
    let text = format!("will not overwrite just-created {to} with {from}");
    said(io::ErrorKind::AlreadyExists, text)
}

pub(crate) fn cannot<'a>(
    action: &'a str,
    path: &'a Path,
) -> impl FnOnce(io::Error) -> io::Error + 'a {
    move |error| {
        failed(error, || {
            format!("cannot {action} {}", bu_quote::diagnostic(path))
        })
    }
}
