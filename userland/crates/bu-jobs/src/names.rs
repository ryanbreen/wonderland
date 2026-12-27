//! What a name means to a shell, as `type` tells it.
use bu_prompt::commands::{Said, Speaks};

type Bytes = Vec<u8>;

/// What a command name can be.
pub enum Meaning {
    Alias(Bytes),
    Keyword,
    Function,
    Builtin,
    /// A built-in that POSIX calls special, which comes before functions.
    Special,
    Hashed(Bytes),
    File(Bytes),
}

impl Meaning {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Alias(_) => "alias",
            Self::Keyword => "keyword",
            Self::Function => "function",
            Self::Builtin | Self::Special => "builtin",
            Self::Hashed(_) | Self::File(_) => "file",
        }
    }
}

/// A shell that knows what its names mean.
pub trait Names: Speaks {
    /// Every meaning of a command name, the one that counts first. `functions` says whether
    /// functions count, and `all` whether to go on after the first program.
    fn meanings(&mut self, name: &[u8], functions: bool, all: bool) -> Vec<Meaning>;
    /// The text of a function, to show after its name.
    fn function_text(&self, _name: &[u8]) -> Bytes {
        Bytes::new()
    }
    /// A line that says what a name is.
    fn told(&self, name: &[u8], meaning: &Meaning) -> Bytes {
        let says = |text: &[u8]| [name, b" is ", text, b"\n"].concat();
        match meaning {
            Meaning::Alias(value) => says(&[b"aliased to `", &value[..], b"'"].concat()),
            Meaning::Keyword => says(b"a shell keyword"),
            Meaning::Function => [says(b"a function"), self.function_text(name)].concat(),
            Meaning::Builtin => says(b"a shell builtin"),
            Meaning::Special => says(b"a special shell builtin"),
            Meaning::Hashed(path) => says(&[b"hashed (", &path[..], b")"].concat()),
            Meaning::File(path) => says(path),
        }
    }
}

/// `type` with these options, of a, f, p, P, and t. The result is the status.
pub fn type_<S: Names>(shell: &mut S, options: &[u8], names: &[Bytes]) -> Result<i32, S::Stop> {
    let has = |letter| options.contains(&letter);
    let mut status = 0;
    for name in names {
        let functions = !has(b'f') && !has(b'P');
        let mut meanings = shell.meanings(name, functions, has(b'a'));
        if has(b'P') {
            meanings.retain(|meaning| matches!(meaning, Meaning::File(_) | Meaning::Hashed(_)));
        }
        if has(b'a') {
            meanings.retain(|meaning| !matches!(meaning, Meaning::Hashed(_)));
        }
        if !has(b'a') {
            meanings.truncate(1);
        }
        if meanings.is_empty() {
            if !has(b't') && !has(b'p') && !has(b'P') {
                let subject = [b"type: ", &name[..]].concat();
                shell.say(Said::About(subject, "not found".into()))?;
            }
            status = 1;
            continue;
        }
        let mut text = Vec::new();
        for meaning in meanings {
            if has(b't') {
                text.extend(meaning.kind().as_bytes());
                text.push(b'\n');
            } else if has(b'p') || has(b'P') {
                if let Meaning::File(path) | Meaning::Hashed(path) = meaning {
                    text.extend([&path[..], b"\n"].concat());
                }
            } else {
                text.extend(shell.told(name, &meaning));
            }
        }
        status = shell.say(Said::Text("type", text))?.max(status);
    }
    Ok(status)
}
