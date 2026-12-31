//! Showing a page in a web browser (-H).
use std::{
    env,
    ffi::{OsStr, OsString},
    fs::{self, DirBuilder},
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::DirBuilderExt,
    },
    path::{Path, PathBuf},
    process::Command,
};

/// What to try when nothing names a browser: what Debian calls the one that is chosen,
/// and man(1)'s own.
const USUAL: &str = "www-browser:lynx";

/// A folder that only its owner can look into, which goes away with the page.
struct Folder(PathBuf);

impl Folder {
    fn new() -> io::Result<Self> {
        loop {
            let mut random = [0; 8];
            bu_sys::random_bytes(&mut random)?;
            let name = format!("man{:016x}", u64::from_ne_bytes(random));
            let path = env::temp_dir().join(name);
            match DirBuilder::new().mode(0o700).create(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                result => return result.map(|()| Self(path)),
            }
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Put `file` for `%s`, a colon for `%c`, and a percent sign for `%%` in a word. The
/// second value tells whether the file is in it.
fn filled(word: &OsStr, file: &Path) -> (OsString, bool) {
    let mut out = Vec::new();
    let mut found = false;
    let mut bytes = word.as_bytes().iter().peekable();
    while let Some(&b) = bytes.next() {
        let with = match (b, bytes.peek()) {
            (b'%', Some(b's')) => file.as_os_str().as_bytes(),
            (b'%', Some(b'c')) => b":",
            (b'%', Some(b'%')) => b"%",
            _ => {
                out.push(b);
                continue;
            }
        };
        found |= bytes.next() == Some(&b's');
        out.extend_from_slice(with);
    }
    (OsString::from_vec(out), found)
}

fn command(text: &OsStr, file: &Path) -> io::Result<Command> {
    let words = bu_page::command(text)?;
    let mut command = Command::new(filled(words.get_program(), file).0);
    let mut placed = false;
    for word in words.get_args() {
        let (word, found) = filled(word, file);
        placed |= found;
        command.arg(word);
    }
    if !placed {
        command.arg(file);
    }
    Ok(command)
}

/// Show a document: with `own`, or else with the first of BROWSER's commands that works.
pub fn display(document: &[u8], own: Option<&OsStr>, title: &OsStr) -> io::Result<()> {
    let given = own.filter(|name| !name.is_empty()).map(OsStr::to_owned);
    let browsers = given
        .or_else(|| env::var_os("BROWSER").filter(|list| !list.is_empty()))
        .unwrap_or_else(|| USUAL.into());
    let folder = Folder::new()?;
    let mut name = title.to_owned();
    name.push(".html");
    let file = folder.0.join(name);
    fs::write(&file, document)?;
    let mut last = io::Error::other("BROWSER names no browser");
    for browser in browsers
        .as_bytes()
        .split(|&b| b == b':')
        .filter(|b| !b.is_empty())
    {
        let browser = OsStr::from_bytes(browser);
        let shown = command(browser, &file).and_then(|mut command| {
            bu_sys::launch::with_pager_signals(|| match command.status()? {
                status if status.success() => Ok(()),
                status => Err(io::Error::other(status.to_string())),
            })
        });
        let reason = match shown {
            Ok(()) => return Ok(()),
            Err(e) => bu_diag::file_error(&e),
        };
        last = io::Error::other(format!(
            "cannot show it with {}: {reason}",
            browser.display()
        ));
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_goes_where_the_command_says() {
        let words = |text: &str| {
            let command = command(OsStr::new(text), Path::new("/t/a b.html")).unwrap();
            let words = [command.get_program()]
                .into_iter()
                .chain(command.get_args());
            words
                .map(|w| w.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(words("lynx -x"), ["lynx", "-x", "/t/a b.html"]);
        assert_eq!(
            words("b 'u%cfile//%s' 5%%"),
            ["b", "u:file///t/a b.html", "5%"]
        );
        assert_eq!(words("b 5%"), ["b", "5%", "/t/a b.html"]);
    }
}
