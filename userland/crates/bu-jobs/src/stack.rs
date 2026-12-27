//! The directories that `pushd` and `popd` go to and come back from.
use bu_prompt::commands::{Said, Speaks};
use std::collections::VecDeque;

type Bytes = Vec<u8>;

const DIRS: &str = "[-clpv] [+N] [-N]";
const POPD: &str = "[-n] [+N | -N]";
const PUSHD: &str = "[-n] [+N | -N | dir]";

/// A place in the stack, as `+N` counts from its top and `-N` from its end.
#[derive(Clone, Copy)]
pub struct Count {
    back: bool,
    number: usize,
}

impl Count {
    pub fn new(word: &[u8]) -> Option<Self> {
        let (sign, digits) = word.split_first()?;
        let known = b"+-".contains(sign) && digits.iter().all(u8::is_ascii_digit);
        let digits = std::str::from_utf8(digits).ok().filter(|_| known)?;
        Some(Self {
            back: *sign == b'-',
            number: digits.parse().ok()?,
        })
    }

    /// The index in a stack of so many directories.
    pub fn index(self, size: usize) -> Option<usize> {
        let last = size.checked_sub(1)?.checked_sub(self.number)?;
        Some(if self.back { last } else { self.number })
    }
}

/// A shell with such a stack.
pub trait Directories: Speaks {
    /// The working directory, by the name that the shell has for it.
    fn place(&self) -> Bytes;
    /// The directories below it, from the top on.
    fn others(&self) -> Vec<Bytes>;
    fn set_others(&mut self, others: Vec<Bytes>);
    /// A name with `~` for the home directory.
    fn with_tilde(&self, name: &[u8]) -> Bytes;
    /// Go to a directory, for the built-in of this name. The result is the status.
    fn go(&mut self, name: &'static str, directory: &[u8]) -> Result<i32, Self::Stop>;
    /// The name of the working directory for `dirs`, which can say that it is gone.
    fn shown_place(&mut self) -> Bytes {
        self.place()
    }
    /// Whether the shell must not go anywhere, after an error that says so.
    fn is_held(&mut self, _name: &'static str) -> bool {
        false
    }

    /// The working directory, and then the others.
    fn stack(&self) -> VecDeque<Bytes> {
        let mut all = VecDeque::from(self.others());
        all.push_front(self.place());
        all
    }
}

/// The words of `pushd` or `popd`.
struct Asked<'a> {
    /// Change only the stack, and stay in the directory.
    stays: bool,
    count: Option<(Count, &'a Bytes)>,
    rest: &'a [Bytes],
}

fn read<'a, S: Directories>(
    shell: &mut S,
    name: &'static str,
    args: &'a [Bytes],
    synopsis: &'static str,
) -> Result<Result<Asked<'a>, i32>, S::Stop> {
    let mut asked = Asked {
        stays: false,
        count: None,
        rest: args,
    };
    while let Some((word, after)) = asked.rest.split_first() {
        match &word[..] {
            b"-n" => asked.stays = true,
            b"--" => {
                asked.rest = after;
                break;
            }
            b"-" => break,
            _ if word.starts_with(b"-") || word.starts_with(b"+") => {
                let Some(count) = Count::new(word) else {
                    return invalid(shell, name, word, "invalid number", synopsis).map(Err);
                };
                asked.count = Some((count, word));
            }
            _ => break,
        }
        asked.rest = after;
    }
    Ok(Ok(asked))
}

fn about(name: &str, word: &[u8]) -> Bytes {
    [name.as_bytes(), b": ", word].concat()
}

fn invalid<S: Speaks>(
    shell: &mut S,
    name: &'static str,
    word: &[u8],
    reason: &str,
    synopsis: &'static str,
) -> Result<i32, S::Stop> {
    shell.say(Said::About(about(name, word), reason.into()))?;
    shell.say(Said::Usage(name, synopsis))
}

fn out_of_range<S: Directories>(
    shell: &mut S,
    name: &'static str,
    word: &[u8],
) -> Result<i32, S::Stop> {
    let (subject, reason) = match shell.others().is_empty() {
        true => (name.into(), "directory stack empty"),
        false => (about(name, word), "directory stack index out of range"),
    };
    shell.say(Said::About(subject, reason.into()))?;
    Ok(1)
}

fn show<S: Directories>(shell: &mut S, name: &'static str) -> Result<i32, S::Stop> {
    let all = shell.stack();
    let shown: Vec<_> = all.iter().map(|path| shell.with_tilde(path)).collect();
    shell.say(Said::Text(name, [&shown.join(&b' ')[..], b"\n"].concat()))
}

/// Run `dirs`, `popd`, or `pushd` with the arguments after its name. The result is the status.
pub fn run<S: Directories>(
    shell: &mut S,
    name: &'static str,
    args: &[Bytes],
) -> Result<i32, S::Stop> {
    match name {
        "dirs" => dirs(shell, args),
        "popd" => popd(shell, args),
        _ => pushd(shell, args),
    }
}

/// Whether `dirs` only shows something.
pub fn only_shows(args: &[Bytes]) -> bool {
    !args.iter().any(|arg| arg == b"-c")
}

fn dirs<S: Directories>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    let (mut clear, mut long, mut lines, mut numbers) = (false, false, false, false);
    let mut one = None;
    for word in args {
        match &word[..] {
            b"-c" => clear = true,
            b"-l" => long = true,
            b"-p" => lines = true,
            b"-v" => numbers = true,
            b"--" => break,
            _ => match Count::new(word) {
                Some(count) => one = Some((count, &word[1..])),
                None => {
                    let signed = word.starts_with(b"-") || word.starts_with(b"+");
                    let reason = if signed {
                        "invalid number"
                    } else {
                        "invalid option"
                    };
                    return invalid(shell, "dirs", word, reason, DIRS);
                }
            },
        }
    }
    if clear {
        shell.set_others(Vec::new());
        return Ok(0);
    }
    let mut all = shell.stack();
    all[0] = shell.shown_place();
    let mut chosen = 0..all.len();
    if let Some((count, word)) = one {
        let Some(index) = count.index(all.len()) else {
            return out_of_range(shell, "dirs", word);
        };
        chosen = index..index + 1;
    }
    let shown = chosen.map(|i| {
        let path = if long {
            all[i].clone()
        } else {
            shell.with_tilde(&all[i])
        };
        if numbers {
            [format!("{i:2}  ").as_bytes(), &path].concat()
        } else {
            path
        }
    });
    let shown: Vec<_> = shown.collect();
    let between = if lines || numbers { b'\n' } else { b' ' };
    let text = [&shown.join(&between)[..], b"\n"].concat();
    shell.say(Said::Text("dirs", text))
}

fn pushd<S: Directories>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    if shell.is_held("pushd") {
        return Ok(1);
    }
    let asked = match read(shell, "pushd", args, PUSHD)? {
        Ok(asked) => asked,
        Err(status) => return Ok(status),
    };
    let mut all = shell.stack();
    if let Some((count, word)) = asked.count {
        let Some(index) = count.index(all.len()) else {
            return out_of_range(shell, "pushd", word);
        };
        all.rotate_left(index);
    } else if let [directory, more @ ..] = asked.rest {
        if !more.is_empty() {
            shell.say(Said::About("pushd".into(), "too many arguments".into()))?;
            return Ok(1);
        }
        if asked.stays {
            let mut others = shell.others();
            others.insert(0, directory.clone());
            shell.set_others(others);
            return show(shell, "pushd");
        }
        let status = shell.go("pushd", directory)?;
        if status != 0 {
            return Ok(status);
        }
        shell.set_others(all.into());
        return show(shell, "pushd");
    } else if asked.stays {
        return Ok(0);
    } else if all.len() < 2 {
        shell.say(Said::About("pushd".into(), "no other directory".into()))?;
        return Ok(1);
    } else {
        all.swap(0, 1);
    }
    let top = all.pop_front().unwrap_or_default();
    if asked.stays {
        shell.set_others(all.into());
        return Ok(0);
    }
    let status = shell.go("pushd", &top)?;
    if status != 0 {
        return Ok(status);
    }
    shell.set_others(all.into());
    show(shell, "pushd")
}

fn popd<S: Directories>(shell: &mut S, args: &[Bytes]) -> Result<i32, S::Stop> {
    if !shell.others().is_empty() && shell.is_held("popd") {
        return Ok(1);
    }
    let asked = match read(shell, "popd", args, POPD)? {
        Ok(asked) => asked,
        Err(status) => return Ok(status),
    };
    if let Some(word) = asked.rest.first() {
        return invalid(shell, "popd", word, "invalid argument", POPD);
    }
    let mut others = shell.others();
    let size = others.len() + 1;
    let index = match asked.count {
        Some((count, _)) => count.index(size),
        None => Some(0),
    };
    let Some(index) = index.filter(|_| size > 1) else {
        let word = asked.count.map_or(&b""[..], |(_, word)| word);
        return out_of_range(shell, "popd", word);
    };
    if index == 0 && !asked.stays {
        let status = shell.go("popd", &others[0])?;
        if status != 0 {
            return Ok(status);
        }
    }
    others.remove(index.saturating_sub(1));
    shell.set_others(others);
    show(shell, "popd")
}
