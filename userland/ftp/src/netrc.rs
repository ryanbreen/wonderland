//! The file with the names, the passwords, and the macros for servers.
use std::{
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::PermissionsExt},
    path::Path,
};

pub type Macro = (Vec<u8>, Vec<u8>);

/// What the file says about a server.
#[derive(Default)]
pub struct Entry {
    pub user: Option<Vec<u8>>,
    pub password: Option<Vec<u8>>,
    pub account: Option<Vec<u8>>,
    pub macros: Vec<Macro>,
}

/// The words of the file. Quotation marks hold a word with spaces together,
/// and a backslash takes away what the next character means.
struct Words<'a>(&'a [u8]);
impl<'a> Words<'a> {
    /// The rest of this line, and then its end.
    fn line(&mut self) -> Option<&'a [u8]> {
        let end = self.0.iter().position(|b| *b == b'\n')?;
        let line = &self.0[..end];
        self.0 = &self.0[end + 1..];
        Some(line)
    }
    /// The next word that is no value. A `#` in its place begins a comment, which
    /// goes to the end of the line.
    fn keyword(&mut self) -> Option<Vec<u8>> {
        loop {
            let start = self.0.iter().position(|b| !is_space(b))?;
            self.0 = &self.0[start..];
            if self.0[0] != b'#' {
                return self.next();
            }
            self.line()?;
        }
    }
}
fn is_space(b: &u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b',')
}
impl Iterator for Words<'_> {
    type Item = Vec<u8>;
    fn next(&mut self) -> Option<Vec<u8>> {
        let start = self.0.iter().position(|b| !is_space(b))?;
        self.0 = &self.0[start..];
        let quoted = self.0[0] == b'"';
        let mut word = Vec::new();
        let mut bytes = self.0[usize::from(quoted)..].iter();
        while let Some(b) = bytes.next() {
            match b {
                b'\\' => word.extend(bytes.next()),
                b'"' if quoted => break,
                b if !quoted && is_space(b) => {
                    // The end of the line can end a macro's name.
                    self.0 = &self.0[self.0.len() - bytes.as_slice().len() - 1..];
                    return Some(word);
                }
                b => word.push(*b),
            }
        }
        self.0 = bytes.as_slice();
        Some(word)
    }
}

/// Find the entry of a host in the text of the file. An error is what is wrong
/// with the file.
fn entry(text: &[u8], host: &[u8], private: bool) -> Result<Entry, &'static str> {
    let mut words = Words(text);
    let mut found = Entry::default();
    while let Some(word) = words.keyword() {
        match &word[..] {
            b"machine"
                if words
                    .next()
                    .is_some_and(|name| name.eq_ignore_ascii_case(host)) => {}
            b"default" => {}
            // The entry of another host.
            b"login" | b"password" | b"account" => {
                words.next();
                continue;
            }
            b"macdef" => {
                while words.line().is_some_and(|line| !line.is_empty()) {}
                continue;
            }
            _ => continue,
        }
        while let Some(word) = words.keyword() {
            match &word[..] {
                b"machine" | b"default" => break,
                b"login" => found.user = words.next(),
                b"password" => {
                    found.password = words.next();
                    if !private && found.user.as_deref() != Some(b"anonymous") {
                        return Err("Error: .netrc file is readable by others.\n\
                                    ftp: Remove password or make file unreadable by others.");
                    }
                }
                b"account" => {
                    found.account = words.next();
                    if !private {
                        return Err("Error: .netrc file is readable by others.\n\
                                    ftp: Remove account or make file unreadable by others.");
                    }
                }
                b"macdef" => {
                    let name = words.next().unwrap_or_default();
                    words.line();
                    let mut text = Vec::new();
                    loop {
                        match words.line() {
                            None => return Err("Macro definition missing null line terminator."),
                            Some(b"") => break,
                            Some(line) => text.extend([line, b"\n"].concat()),
                        }
                    }
                    found.macros.push((name, text));
                }
                other => {
                    let text = [b"ftp: Unknown .netrc keyword ", other, b"\n"].concat();
                    let _ = io::stderr().write_all(&text);
                }
            }
        }
        break;
    }
    Ok(found)
}

/// Read the entry of a host. A file that is not there has none.
pub fn read(path: &Path, host: &[u8]) -> io::Result<Entry> {
    let (text, mode) = match std::fs::read(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Entry::default()),
        Err(e) => {
            let name = String::from_utf8_lossy(path.as_os_str().as_bytes()).into_owned();
            return Err(bu_diag::labeled(name, e));
        }
        Ok(text) => (text, std::fs::metadata(path)?.permissions().mode()),
    };
    entry(&text, host, mode & 0o077 == 0).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &[u8] = b"# a comment\nmachine other login x password y\n\
        macdef m\nmachine host login no\n\nmachine third login machine password host\n\
        # machine host login olduser \\\n\
        machine Host # login old\n\tlogin fred\n\tpassword \"se cret#1\" account a\\ b\n\
        macdef init\npwd\nsize $1\n\ndefault login anonymous password me@\n";

    #[test]
    fn an_entry_has_the_words_and_the_macros_of_its_host() {
        let found = entry(TEXT, b"host", true).unwrap();
        assert_eq!(found.user.unwrap(), b"fred");
        assert_eq!(found.password.unwrap(), b"se cret#1");
        assert_eq!(found.account.unwrap(), b"a b");
        assert_eq!(
            found.macros,
            [(b"init".to_vec(), b"pwd\nsize $1\n".to_vec())]
        );
        assert_eq!(entry(TEXT, b"x", false).unwrap().password.unwrap(), b"me@");
    }

    #[test]
    fn secrets_that_others_can_read_and_open_macros_are_errors() {
        assert!(entry(TEXT, b"other", false).is_err());
        assert!(entry(b"default macdef m\npwd\n", b"h", true).is_err());
    }
}
