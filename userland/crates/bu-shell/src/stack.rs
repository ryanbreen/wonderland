//! The directories that `pushd` and `popd` go to and come back from.
use crate::{
    ast::Bytes,
    directory,
    shell::{Flow, Shell},
    variables::{Item, Key},
};
use bu_jobs::stack::{self, Count, Directories};
use std::collections::VecDeque;

impl Directories for Shell {
    fn place(&self) -> Bytes {
        // A script can unset PWD, or change it.
        let own = directory::logical(self).ok();
        own.or_else(|| self.value(b"PWD")).unwrap_or_default()
    }
    fn others(&self) -> Vec<Bytes> {
        self.directories.clone()
    }
    fn set_others(&mut self, others: Vec<Bytes>) {
        self.directories = others;
    }
    fn with_tilde(&self, name: &[u8]) -> Bytes {
        Shell::with_tilde(self, name)
    }
    fn go(&mut self, name: &'static str, directory: &[u8]) -> Flow<i32> {
        directory::cd(self, &[name.into(), b"--".to_vec(), directory.to_vec()])
    }
    fn shown_place(&mut self) -> Bytes {
        if let (true, Err(error)) = (self.bash, directory::logical(self)) {
            directory::lost("dirs", &error);
            return b"<no current directory>".to_vec();
        }
        Directories::place(self)
    }
    fn is_held(&mut self, name: &'static str) -> bool {
        self.refuses(name.as_bytes())
    }
}

impl Shell {
    /// The working directory, and then the others from the top on.
    pub fn directory_stack(&self) -> VecDeque<Bytes> {
        self.stack()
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
}

pub fn dirs(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    stack::run(shell, "dirs", &args[1..])
}
pub fn popd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    stack::run(shell, "popd", &args[1..])
}
pub fn pushd(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    stack::run(shell, "pushd", &args[1..])
}
