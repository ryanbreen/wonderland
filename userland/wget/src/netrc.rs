//! The logins of ~/.netrc.
use super::*;
use bu_http::auth::Login;
use std::os::unix::ffi::OsStringExt;

/// What the file has after one `machine`, or after `default`, which names no host.
#[derive(Default)]
pub(super) struct Entry {
    host: Option<Vec<u8>>,
    user: Option<Vec<u8>>,
    password: Option<Vec<u8>>,
}
impl Entry {
    /// Whether the entry has a login, and that of `user` if somebody named one.
    /// FTP has a password for those who give none.
    fn fits(&self, user: Option<&[u8]>, ftp: bool) -> bool {
        let own = self.user.as_deref();
        own.is_some_and(|own| user.is_none_or(|user| user == own))
            && (ftp || self.password.is_some())
    }
}

struct Words<'a> {
    rest: &'a [u8],
    line: usize,
}
impl Words<'_> {
    /// Go to the next line.
    fn skip_line(&mut self) {
        let end = self.rest.iter().position(|b| *b == b'\n');
        self.rest = end.map_or(&[], |end| &self.rest[end + 1..]);
        self.line += 1;
    }
    /// Go past a macro, which an empty line ends.
    fn skip_macro(&mut self) {
        self.next();
        self.skip_line();
        while !self.rest.is_empty() && !split(self.rest, b'\n').0.trim_ascii().is_empty() {
            self.skip_line();
        }
    }
}
impl Iterator for Words<'_> {
    type Item = Vec<u8>;
    /// The next word. Quotes around it can hold spaces, a backslash takes the
    /// character after it as it is, and a word cannot start with #, as a comment
    /// does.
    fn next(&mut self) -> Option<Vec<u8>> {
        let quoted = loop {
            match self.rest {
                [] => return None,
                [b'\n' | b'#', ..] => self.skip_line(),
                [b, rest @ ..] if b.is_ascii_whitespace() => self.rest = rest,
                [b'"', rest @ ..] => {
                    self.rest = rest;
                    break true;
                }
                _ => break false,
            }
        };
        let mut word = Vec::new();
        loop {
            match self.rest {
                [] | [b'\n', ..] => break,
                [b'"', rest @ ..] if quoted => {
                    self.rest = rest;
                    break;
                }
                [b, ..] if !quoted && b.is_ascii_whitespace() => break,
                [b'\\', b, rest @ ..] if !matches!(b, b'\r' | b'\n') => {
                    word.push(*b);
                    self.rest = rest;
                }
                [b, rest @ ..] => {
                    word.push(*b);
                    self.rest = rest;
                }
            }
        }
        Some(word)
    }
}

/// Read a file, and pass on each word that means nothing with its line.
fn read(text: &[u8], mut strange: impl FnMut(usize, &[u8])) -> Vec<Entry> {
    let mut words = Words {
        rest: text,
        line: 1,
    };
    let mut entries: Vec<Entry> = Vec::new();
    while let Some(word) = words.next() {
        match (&word[..], entries.last_mut()) {
            (b"machine", _) => entries.push(Entry {
                host: Some(words.next().unwrap_or_default()),
                ..Entry::default()
            }),
            (b"default", _) => entries.push(Entry::default()),
            (b"login", Some(entry)) => entry.user = words.next(),
            (b"password", Some(entry)) => entry.password = words.next(),
            (b"login" | b"password" | b"account" | b"port", _) => drop(words.next()),
            (b"macdef", _) => words.skip_macro(),
            _ => strange(words.line, &word),
        }
    }
    entries
}

impl Options {
    /// The login that ~/.netrc has for a server, and for one user there if somebody
    /// named one. Only FTP takes the one for all others.
    pub fn kept(&self, url: &Url, user: Option<&[u8]>) -> Result<Option<Login>> {
        if self.no_netrc {
            return Ok(None);
        }
        let entries = self.netrc.get_or_init(|| {
            let Some(path) = options::home(".netrc") else {
                return Vec::new();
            };
            let text = std::fs::read(&path).unwrap_or_default();
            read(&text, |line, word| {
                let (path, word) = (path.display(), String::from_utf8_lossy(word));
                self.note(format_args!(
                    "wget: {path}:{line}: unknown token \"{word}\"\n"
                ));
            })
        });
        let ftp = url.scheme.is_ftp();
        let find = |host: Option<&[u8]>| {
            entries.iter().find(|entry| {
                let same = match (host, &entry.host) {
                    (Some(host), Some(own)) => own.eq_ignore_ascii_case(host),
                    (host, own) => host.is_none() && own.is_none(),
                };
                same && entry.fits(user, ftp)
            })
        };
        let found = find(Some(&url.host)).or_else(|| find(None).filter(|_| ftp));
        let Some(Entry { user, password, .. }) = found else {
            return Ok(None);
        };
        let text = |text: &Vec<u8>| OsString::from_vec(text.clone());
        let password = password.as_ref().map_or(ftp::PASSWORD.into(), text);
        Login::new(None, user.as_ref().map(text).as_ref(), Some(&password))
    }
}

#[cfg(test)]
#[test]
fn words_of_a_netrc_file() {
    let text = b"hello machine a.test login me password \"a \\\"b\" # login no
machine b.test port 21 password a\\ b\\\\c#d login \"x y\"z
macdef init
machine c.test login no

default account login login \"\" password\r\n#no\r\npw\r\nmachine d.test password \"open\nend";
    let mut strange = Vec::new();
    let entries = read(text, |line, word| {
        strange.push((line, String::from_utf8(word.to_vec()).unwrap()));
    });
    let show = |part: &Option<Vec<u8>>| match part {
        Some(part) => String::from_utf8(part.clone()).unwrap(),
        None => "-".to_string(),
    };
    let all: Vec<_> = entries
        .iter()
        .map(|entry| [&entry.host, &entry.user, &entry.password].map(show))
        .collect();
    assert_eq!(
        all,
        [
            ["a.test", "me", "a \"b"],
            ["b.test", "x y", "a b\\c#d"],
            ["-", "", "pw"],
            ["d.test", "-", "open"],
        ]
    );
    let words = [(1, "hello"), (2, "z"), (10, "end")];
    assert_eq!(strange, words.map(|(line, word)| (line, word.to_string())));
}
