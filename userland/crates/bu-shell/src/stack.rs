//! The directories that `pushd` and `popd` go to and come back from.
use crate::{
    ast::Bytes,
    builtins::{usage, write_out},
    directory,
    shell::{Flow, Shell},
    variables::{Item, Key},
};
use std::collections::VecDeque;

const DIRS: &str = "[-clpv] [+N] [-N]";
const POPD: &str = "[-n] [+N | -N]";
const PUSHD: &str = "[-n] [+N | -N | dir]";

/// A place in the stack, as `+N` counts from its top and `-N` from its end.
#[derive(Clone, Copy)]
struct Count {
    back: bool,
    number: usize,
}

impl Count {
    fn new(word: &[u8]) -> Option<Self> {
        let (sign, digits) = word.split_first()?;
        let known = b"+-".contains(sign) && digits.iter().all(u8::is_ascii_digit);
        let digits = std::str::from_utf8(digits).ok().filter(|_| known)?;
        Some(Self {
            back: *sign == b'-',
            number: digits.parse().ok()?,
        })
    }

    /// The index in a stack of so many directories.
    fn index(self, size: usize) -> Option<usize> {
        let last = size.checked_sub(1)?.checked_sub(self.number)?;
        Some(if self.back { last } else { self.number })
    }
}

/// The words of `pushd` or `popd`.
struct Asked<'a> {
    /// Change only the stack, and stay in the directory.
    stays: bool,
    count: Option<(Count, &'a Bytes)>,
    rest: &'a [Bytes],
}

fn read<'a>(shell: &Shell, args: &'a [Bytes], synopsis: &str) -> Result<Asked<'a>, i32> {
    let mut asked = Asked {
        stays: false,
        count: None,
        rest: &args[1..],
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
                    return Err(invalid(shell, args, word, "invalid number", synopsis));
                };
                asked.count = Some((count, word));
            }
            _ => break,
        }
        asked.rest = after;
    }
    Ok(asked)
}

fn invalid(shell: &Shell, args: &[Bytes], word: &[u8], reason: &str, synopsis: &str) -> i32 {
    shell.error_about(&[&args[0][..], b": ", word].concat(), reason);
    usage(shell, &String::from_utf8_lossy(&args[0]), synopsis)
}

impl Shell {
    /// The working directory, and then the others from the top on.
    pub fn directory_stack(&self) -> VecDeque<Bytes> {
        let mut all = VecDeque::from(self.directories.clone());
        // A script can unset PWD, or change it.
        let own = directory::logical(self).ok();
        all.push_front(own.or_else(|| self.value(b"PWD")).unwrap_or_default());
        all
    }

    /// The home directory of a user, or what a tilde with a sign or with a
    /// number stands for in bash.
    pub fn tilde(&self, user: &[u8]) -> Option<Bytes> {
        match user {
            b"" => return self.home(),
            b"+" if self.bash => return self.value(b"PWD"),
            b"-" if self.bash => return self.value(b"OLDPWD"),
            _ => {}
        }
        let count = match user[0] {
            b'0'..=b'9' => Count::new(&[b"+", user].concat()),
            _ => Count::new(user),
        };
        let Some(count) = count.filter(|_| self.bash) else {
            return bu_sys::shell::home_directory(user);
        };
        let all = self.directory_stack();
        all.get(count.index(all.len())?).cloned()
    }

    /// Assign to an element of `DIRSTACK`. The first is where the shell is,
    /// and stays, as does the number of them.
    pub fn put_directory(&mut self, index: u64, value: &[u8], append: bool) {
        let index = usize::try_from(index).ok().and_then(|i| i.checked_sub(1));
        if let Some(directory) = index.and_then(|i| self.directories.get_mut(i)) {
            if !append {
                directory.clear();
            }
            directory.extend(value);
        }
    }

    /// The same for all elements.
    pub fn put_directories(&mut self, items: &[Item], append: bool) -> Flow {
        let size = self.directories.len() as u64 + 1;
        let mut next = if append { size } else { 0 };
        for item in items {
            if let Some(subscript) = &item.subscript {
                if let Key::Index(index) = self.key(b"DIRSTACK", subscript)? {
                    next = index;
                }
            }
            self.put_directory(next, &item.value, item.append);
            next = next.saturating_add(1);
        }
        Ok(())
    }

    fn write_directories(&self, name: &[u8]) -> Flow<i32> {
        let all = self.directory_stack();
        let shown: Vec<_> = all.iter().map(|path| self.with_tilde(path)).collect();
        write_out(self, name, &[&shown.join(&b' ')[..], b"\n"].concat())
    }

    fn out_of_range(&self, args: &[Bytes], word: &[u8]) -> i32 {
        if self.directories.is_empty() {
            self.error_about(&args[0], "directory stack empty");
        } else {
            let subject = [&args[0][..], b": ", word].concat();
            self.error_about(&subject, "directory stack index out of range");
        }
        1
    }

    /// Go to a directory, for the built-in of this name.
    fn go_to(&mut self, name: &Bytes, directory: &Bytes) -> Flow<i32> {
        directory::cd(self, &[name.clone(), b"--".to_vec(), directory.clone()])
    }
}

pub fn dirs(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (mut clear, mut long, mut lines, mut numbers) = (false, false, false, false);
    let mut one = None;
    for word in &args[1..] {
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
                    return Ok(invalid(shell, args, word, reason, DIRS));
                }
            },
        }
    }
    if clear {
        shell.directories.clear();
        return Ok(0);
    }
    let mut all = shell.directory_stack();
    if let (true, Err(error)) = (shell.bash, directory::logical(shell)) {
        directory::lost("dirs", &error);
        all[0] = b"<no current directory>".to_vec();
    }
    let mut chosen = 0..all.len();
    if let Some((count, word)) = one {
        let Some(index) = count.index(all.len()) else {
            return Ok(shell.out_of_range(args, word));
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
    write_out(shell, b"dirs", &[&shown.join(&between)[..], b"\n"].concat())
}

pub fn pushd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if shell.refuses(&args[0]) {
        return Ok(1);
    }
    let asked = match read(shell, args, PUSHD) {
        Ok(asked) => asked,
        Err(status) => return Ok(status),
    };
    let mut all = shell.directory_stack();
    if let Some((count, word)) = asked.count {
        let Some(index) = count.index(all.len()) else {
            return Ok(shell.out_of_range(args, word));
        };
        all.rotate_left(index);
    } else if let [directory, more @ ..] = asked.rest {
        if !more.is_empty() {
            shell.error_about(&args[0], "too many arguments");
            return Ok(1);
        }
        if asked.stays {
            shell.directories.insert(0, directory.clone());
            return shell.write_directories(&args[0]);
        }
        let status = shell.go_to(&args[0], directory)?;
        if status != 0 {
            return Ok(status);
        }
        shell.directories = all.into();
        return shell.write_directories(&args[0]);
    } else if asked.stays {
        return Ok(0);
    } else if all.len() < 2 {
        shell.error_about(&args[0], "no other directory");
        return Ok(1);
    } else {
        all.swap(0, 1);
    }
    let top = all.pop_front().unwrap_or_default();
    if asked.stays {
        shell.directories = all.into();
        return Ok(0);
    }
    let status = shell.go_to(&args[0], &top)?;
    if status != 0 {
        return Ok(status);
    }
    shell.directories = all.into();
    shell.write_directories(&args[0])
}

pub fn popd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    if !shell.directories.is_empty() && shell.refuses(&args[0]) {
        return Ok(1);
    }
    let asked = match read(shell, args, POPD) {
        Ok(asked) => asked,
        Err(status) => return Ok(status),
    };
    if let Some(word) = asked.rest.first() {
        return Ok(invalid(shell, args, word, "invalid argument", POPD));
    }
    let size = shell.directories.len() + 1;
    let index = match asked.count {
        Some((count, _)) => count.index(size),
        None => Some(0),
    };
    let Some(index) = index.filter(|_| size > 1) else {
        let word = asked.count.map_or(&b""[..], |(_, word)| word);
        return Ok(shell.out_of_range(args, word));
    };
    if index == 0 && !asked.stays {
        let top = shell.directories[0].clone();
        let status = shell.go_to(&args[0], &top)?;
        if status != 0 {
            return Ok(status);
        }
    }
    shell.directories.remove(index.saturating_sub(1));
    shell.write_directories(&args[0])
}
