//! What stands for something else in a value: %h and its like, ${NAME}, and ~.
use std::{env, os::unix::ffi::OsStringExt};

/// The meaning of each letter that a value can have after a `%`.
#[derive(Clone, Default)]
pub struct Tokens(Vec<(u8, Vec<u8>)>);
impl Tokens {
    pub fn set(&mut self, letter: u8, value: impl Into<Vec<u8>>) {
        self.0.retain(|(own, _)| *own != letter);
        self.0.push((letter, value.into()));
    }
    /// Only these letters of all of them.
    pub fn only(&self, letters: &[u8]) -> Self {
        let kept = self.0.iter().filter(|(letter, _)| letters.contains(letter));
        Self(kept.cloned().collect())
    }
    /// Put the values in. `variables` lets ${NAME} stand for one of the environment.
    pub fn expand(&self, text: &[u8], variables: bool) -> Result<Vec<u8>, String> {
        let mut out = Vec::with_capacity(text.len());
        let mut rest = text;
        while let [byte, more @ ..] = rest {
            rest = more;
            match (byte, more) {
                (b'%', [b'%', more @ ..]) => {
                    out.push(b'%');
                    rest = more;
                }
                (b'%', [letter, more @ ..]) => {
                    let value = self.0.iter().find(|(own, _)| own == letter);
                    let (_, value) = value
                        .ok_or_else(|| format!("%{} means nothing here", letter.escape_ascii()))?;
                    out.extend(value);
                    rest = more;
                }
                (b'%', []) => return Err("a % at the end means nothing".into()),
                (b'$', [b'{', more @ ..]) if variables => {
                    let end = more.iter().position(|b| *b == b'}');
                    let end = end.ok_or("a ${ without its }")?;
                    let name = String::from_utf8_lossy(&more[..end]).into_owned();
                    let odd = name.is_empty() || name.contains(['=', '\0']);
                    let value = (!odd).then(|| env::var_os(&name)).flatten();
                    let value =
                        value.ok_or_else(|| format!("the environment has no variable {name}"))?;
                    out.extend(value.into_vec());
                    rest = &more[end + 1..];
                }
                _ => out.push(*byte),
            }
        }
        Ok(out)
    }
}

/// A path that ~ begins, which is the home of the user, or that of another one after ~NAME.
pub fn at_home(path: &[u8], home: &[u8]) -> Result<Vec<u8>, String> {
    let Some(rest) = path.strip_prefix(b"~") else {
        return Ok(path.to_vec());
    };
    let end = rest.iter().position(|b| *b == b'/').unwrap_or(rest.len());
    let (name, rest) = rest.split_at(end);
    let found = match name.is_empty() {
        true => home.to_vec(),
        false => bu_sys::shell::home_directory(name)
            .ok_or_else(|| format!("there is no user {}", String::from_utf8_lossy(name)))?,
    };
    Ok([&found, rest].concat())
}

#[test]
fn letters_and_variables() {
    let mut tokens = Tokens::default();
    tokens.set(b'h', "web");
    tokens.set(b'p', "22");
    let expand = |text: &str, variables| {
        let out = tokens.expand(text.as_bytes(), variables);
        out.map(|out| String::from_utf8(out).unwrap())
    };
    assert_eq!(expand("[%h]:%p%%", true).as_deref(), Ok("[web]:22%"));
    assert_eq!(expand("${h}$", false).as_deref(), Ok("${h}$"));
    assert!(expand("%x", true).is_err() && expand("a%", true).is_err());
    assert!(expand("${", true).is_err() && expand("${}", true).is_err());
    assert!(tokens.only(b"p").expand(b"%h", true).is_err());
}
