//! The files of a user's own that nobody has to name: plug-ins, packages, and all that is in the
//! folders of runtimepath. Vim's reference manual, load-plugins, packages, and :runtime. A
//! folder counts by its whole name only, so that the current one never has a file that runs, and
//! each file has to be safe as ~/.vimrc has.
use super::{
    files,
    functions::ARGUMENT_REQUIRED,
    names::{Pattern, Rules},
    recovery, Editor, Input, Result,
};
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

const NOT_FOUND: &str = "E919: Directory not found in 'packpath':";
const TRAILING: &str = "E488: Trailing characters:";
const NO_COMPILER: &str = "E666: Compiler not supported:";

/// Which folders of runtimepath count: those with after/ at the end hold what comes last.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Part {
    Before,
    After,
    All,
}

/// Where :runtime looks, which its first word can say.
#[derive(Clone, Copy, Default)]
struct Places {
    path: bool,
    start: bool,
    opt: bool,
}

/// How a file is run that nobody named.
#[derive(Clone, Copy, PartialEq)]
enum When {
    /// As one of the startup files, whose errors come together.
    Starting,
    Now,
}

fn is_after(folder: &Path) -> bool {
    folder.ends_with("after")
}
fn bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// The files below a folder that a pattern stands for, by their names.
fn files_below(folder: &Path, pattern: &[u8]) -> Vec<PathBuf> {
    let start = bytes(folder).len() + 1;
    let is_wild = |(at, b): (usize, &u8)| b"*?[".contains(b).then_some(start + at);
    let wild: Vec<_> = pattern.iter().enumerate().filter_map(is_wild).collect();
    let text = [bytes(folder), b"/", pattern].concat();
    let files = match wild.is_empty() {
        true => vec![text],
        false => Pattern { text, wild }.files(&Rules::default()),
    };
    let mut found: Vec<_> = files
        .into_iter()
        .map(|f| PathBuf::from(OsString::from_vec(f)))
        .collect();
    found.retain(|file| file.is_file());
    found
}

/// The parts of a list of folders between commas, as they are there.
fn parts(value: &[u8]) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut escaped = false;
    for &b in value {
        match all.last_mut() {
            _ if b == b',' && !escaped => all.push(Vec::new()),
            Some(part) => part.push(b),
            None => {}
        }
        escaped = b == b'\\' && !escaped;
    }
    all.retain(|part| !part.is_empty());
    all
}
/// The whole name of a folder in such a list, if it has one.
fn folder_of(part: &[u8]) -> Option<PathBuf> {
    let name = recovery::folders(part).into_iter().next()?;
    let folder = PathBuf::from(OsString::from_vec(files::expanded(&name)));
    folder.is_absolute().then_some(folder)
}

impl Editor {
    fn folders_of(&self, option: &str) -> Vec<PathBuf> {
        let parts = parts(self.value(option));
        parts.iter().filter_map(|part| folder_of(part)).collect()
    }
    /// The folders of runtimepath.
    pub(crate) fn runtime_folders(&self) -> Vec<PathBuf> {
        self.folders_of("runtimepath")
    }
    /// The packages in the folders of packpath with a name, or all: each with the folder of
    /// packpath that has it. Those that are only there on demand are in opt/.
    pub(crate) fn packages(&self, on_demand: bool, name: Option<&[u8]>) -> Vec<(PathBuf, PathBuf)> {
        let kind = if on_demand { "opt" } else { "start" };
        let inside = |folder: &Path| {
            let entries = fs::read_dir(folder).into_iter().flatten().flatten();
            let paths = entries.map(|entry| entry.path());
            let mut paths: Vec<_> = paths
                .filter(|path| {
                    !path
                        .file_name()
                        .is_some_and(|n| n.as_bytes().starts_with(b"."))
                })
                .filter(|path| path.is_dir())
                .collect();
            paths.sort_unstable();
            paths
        };
        let mut found = Vec::new();
        for base in self.folders_of("packpath") {
            for pack in inside(&base.join("pack")) {
                let all = match name {
                    None => inside(&pack.join(kind)),
                    Some(name) => vec![pack.join(kind).join(OsStr::from_bytes(name))],
                };
                let all = all.into_iter().filter(|package| package.is_dir());
                found.extend(all.map(|package| (base.clone(), package)));
            }
        }
        found
    }

    /// The files in the folders of runtimepath that are there for some use, folder by folder.
    pub(crate) fn own_files(&self, patterns: &[&str], part: Part) -> Vec<PathBuf> {
        let mut found = Vec::new();
        for folder in self.runtime_folders() {
            let counts = match part {
                Part::All => true,
                Part::After => is_after(&folder),
                Part::Before => !is_after(&folder),
            };
            if counts {
                let below = patterns.iter();
                found.extend(below.flat_map(|p| files_below(&folder, p.as_bytes())));
            }
        }
        found
    }
    /// The files that go with a name, such as that of a color scheme: those of runtimepath, or
    /// else those of the packages, even if nothing has loaded them yet.
    pub(crate) fn files_for(&self, place: &str, on_demand: bool) -> Vec<PathBuf> {
        let mut found = self.own_files(&[place], Part::All);
        let packages = self.packages(false, None).into_iter();
        let more = if on_demand {
            self.packages(true, None)
        } else {
            Vec::new()
        };
        for (_, package) in packages.chain(more) {
            let files = files_below(&package, place.as_bytes());
            found.extend(
                files
                    .into_iter()
                    .filter(|file| !found.contains(file))
                    .collect::<Vec<_>>(),
            );
        }
        found
    }

    /// Run a file of the user's own.
    fn run_plugin(&mut self, file: &Path, when: When, out: &mut dyn Write) -> Result<()> {
        let starting = std::mem::replace(&mut self.starting, when == When::Starting);
        let mut nobody = io::empty();
        let result = self.source_own(bytes(file), &mut Input::typed(&mut nobody), out);
        let result = match result.and(self.say_pending(out)) {
            // An exception that nothing catches ends the one file.
            Err(super::script::THROWN) if when == When::Starting => self.report_thrown(out),
            result => result,
        };
        self.starting = starting;
        result
    }
    pub(crate) fn read_own(&mut self, files: Vec<PathBuf>, out: &mut dyn Write) -> Result<()> {
        files
            .iter()
            .try_for_each(|file| self.run_plugin(file, When::Now, out))
    }

    /// What is loaded after the startup files.
    pub(crate) fn load_plugins(&mut self, out: &mut dyn Write) -> Result<()> {
        if !self.flag("loadplugins") || self.done() {
            return Ok(());
        }
        const PLUGINS: &[&str] = &["plugin/**/*.vim"];
        self.read_plugins(self.own_files(PLUGINS, Part::Before), When::Starting, out)?;
        if !self.packed {
            self.load_packages(When::Starting, out)?;
        }
        self.read_plugins(self.own_files(PLUGINS, Part::After), When::Starting, out)
    }
    fn read_plugins(&mut self, files: Vec<PathBuf>, when: When, out: &mut dyn Write) -> Result<()> {
        for file in files {
            if self.done() {
                break;
            }
            self.run_plugin(&file, when, out)?;
        }
        Ok(())
    }
    /// Run the plug-ins of a package, and what it has to say about the types of files.
    fn read_package(&mut self, package: &Path, when: When, out: &mut dyn Write) -> Result<()> {
        self.read_plugins(files_below(package, b"plugin/**/*.vim"), when, out)?;
        if !self.finds_types() {
            return Ok(());
        }
        let files = files_below(package, b"ftdetect/*.vim");
        self.as_types(|editor| editor.read_plugins(files, when, out))
    }
    /// Load the packages that are there for every start.
    fn load_packages(&mut self, when: When, out: &mut dyn Write) -> Result<()> {
        self.packed = true;
        let packages = self.packages(false, None);
        for (base, package) in &packages {
            self.add_package(base, package);
        }
        for (_, package) in &packages {
            self.read_package(package, when, out)?;
        }
        Ok(())
    }
    /// Measured: a package goes behind the folder of runtimepath that has it, or that has
    /// others of the same place, and before all that holds what comes last. Its own folder for
    /// that is the first one of those.
    fn add_package(&mut self, base: &Path, package: &Path) {
        let mut all = parts(self.value("runtimepath"));
        let folders: Vec<_> = all.iter().map(|part| folder_of(part)).collect();
        let is = |folder: &Path| folders.iter().flatten().any(|there| there == folder);
        let last = |folder: &Option<PathBuf>| folder.as_deref().is_some_and(is_after);
        let last = folders.iter().position(last).unwrap_or(all.len());
        let after = package.join("after");
        let escaped = |folder: &Path| {
            let mut name = Vec::new();
            for &b in bytes(folder) {
                if b == b',' {
                    name.push(b'\\');
                }
                name.push(b);
            }
            name
        };
        if !is(&after) && after.is_dir() {
            all.insert(last, escaped(&after));
        }
        if !is(package) {
            let near = |folder: &Option<PathBuf>| {
                folder
                    .as_deref()
                    .is_some_and(|folder| folder.starts_with(base))
            };
            let at = folders[..last]
                .iter()
                .position(near)
                .map_or(last, |at| at + 1);
            all.insert(at, escaped(package));
        }
        self.set_text("runtimepath", all.join(&b','));
    }

    /// `:packadd`.
    pub(crate) fn add_packages(
        &mut self,
        args: &[u8],
        only: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        // It changes runtimepath, which nothing in the sandbox can.
        self.trusted()?;
        let name = args.trim_ascii();
        if name.is_empty() {
            return Err(self.blame(b"packadd", ARGUMENT_REQUIRED));
        }
        // One name is one folder.
        let fits = name
            .split(|&b| b == b'/')
            .all(|part| !matches!(part, b"" | b"." | b".."));
        let mut packages = Vec::new();
        if fits {
            if !self.packed {
                packages = self.packages(false, Some(name));
            }
            packages.extend(self.packages(true, Some(name)));
        }
        if packages.is_empty() && !self.packed {
            let place = [b"\"pack/*/opt/", name, b"\""].concat();
            return Err(self.blame(&place, NOT_FOUND));
        }
        for (base, package) in &packages {
            self.add_package(base, package);
            if !only {
                self.read_package(package, When::Now, out)?;
            }
        }
        Ok(())
    }
    /// `:packloadall`.
    pub(crate) fn load_all_packages(
        &mut self,
        args: &[u8],
        again: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.trusted()?;
        let args = args.trim_ascii();
        if !args.is_empty() {
            return Err(self.blame(args, TRAILING));
        }
        match self.packed && !again {
            true => Ok(()),
            false => self.load_packages(When::Now, out),
        }
    }

    /// `:runtime`.
    pub(crate) fn runtime(
        &mut self,
        args: &[u8],
        all: bool,
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut words = args
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
            .peekable();
        let (path, start, opt) = (true, true, true);
        let places = match words.peek().copied() {
            Some(b"START") => Some(Places {
                start,
                ..Places::default()
            }),
            Some(b"OPT") => Some(Places {
                opt,
                ..Places::default()
            }),
            Some(b"PACK") => Some(Places {
                start,
                opt,
                ..Places::default()
            }),
            Some(b"ALL") => Some(Places { path, start, opt }),
            _ => None,
        };
        if places.is_some() {
            words.next();
        }
        let places = places.unwrap_or(Places {
            path,
            ..Places::default()
        });
        let words: Vec<_> = words.collect();
        if words.is_empty() {
            let name: &[u8] = if all { b"runtime!" } else { b"runtime" };
            return Err(self.blame(name, ARGUMENT_REQUIRED));
        }
        let mut folders = Vec::new();
        if places.path {
            folders.extend(self.runtime_folders());
        }
        for (wanted, on_demand) in [(places.start, false), (places.opt, true)] {
            if wanted {
                let packages = self.packages(on_demand, None).into_iter();
                folders.extend(packages.map(|(_, package)| package));
            }
        }
        let mut found = false;
        for folder in folders {
            let files = words.iter().flat_map(|word| files_below(&folder, word));
            for file in files.collect::<Vec<_>>() {
                found = true;
                self.source(bytes(&file), true, input, out)?;
                if !all || self.done() {
                    return Ok(());
                }
            }
        }
        if words == [b"defaults.vim"] && !found {
            return self.source(b"$VIMRUNTIME/defaults.vim", true, input, out);
        }
        Ok(())
    }

    /// `:compiler`, whose file says how a program is called and what its errors look like.
    pub(crate) fn compiler(&mut self, args: &[u8], all: bool, out: &mut dyn Write) -> Result<()> {
        let name = args.trim_ascii();
        if name.is_empty() {
            let mut list = Vec::new();
            for file in self.own_files(&["compiler/*.vim"], Part::All) {
                list.extend_from_slice(bytes(&file));
                list.push(b'\n');
            }
            for known in super::compilers::names() {
                list.extend_from_slice(known.as_bytes());
                list.push(b'\n');
            }
            return out.write_all(&super::seen(&list)).map_err(|_| super::WRITE);
        }
        let plain = !name.iter().any(|b| b"*?[/".contains(b));
        let place = format!("compiler/{}.vim", String::from_utf8_lossy(name));
        let files = match plain {
            true => self.files_for(&place, true),
            false => Vec::new(),
        };
        let known = super::compilers::commands(name).filter(|_| files.is_empty());
        if files.is_empty() && known.is_none() {
            return Err(self.blame(name, NO_COMPILER));
        }
        // Vim's reference manual, compiler-select.
        let before = self.variable(b"g:current_compiler");
        self.forget_variable(b"g:current_compiler");
        if !all {
            self.forget_variable(b"b:current_compiler");
        }
        let set: &[u8] = match all {
            true => b"command -nargs=* CompilerSet set <args>",
            false => b"command -nargs=* CompilerSet setlocal <args>",
        };
        let mut nobody = io::empty();
        self.execute(set, &mut Input::typed(&mut nobody), out)?;
        let result = match known {
            Some(lines) => lines.lines().try_for_each(|line| {
                self.execute(line.as_bytes(), &mut Input::typed(&mut nobody), out)
            }),
            None => self.read_own(files, out),
        };
        let _ = self.execute(
            b"delcommand CompilerSet",
            &mut Input::typed(&mut nobody),
            out,
        );
        result?;
        if let Some(chosen) = self.variable(b"g:current_compiler") {
            self.set_variable(b"b:current_compiler", chosen)?;
        }
        if let (false, Some(before)) = (all, before) {
            self.set_variable(b"g:current_compiler", before)?;
        } else if !all {
            self.forget_variable(b"g:current_compiler");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{run, with_file};
    use crate::value::Value;
    use std::{fs, io, os::unix::fs::PermissionsExt};

    #[test]
    fn a_start_runs_the_plug_ins_of_the_users_own_folders_only() {
        with_file("plugins", b"one\n", |e, dir| {
            let note = "let g:ran = get(g:, 'ran', '') .. expand('<sfile>:t:r')\n";
            for file in [
                "own/plugin/b.vim",
                "own/plugin/in/c.vim",
                "own/after/plugin/z.vim",
                "own/pack/p/start/one/plugin/p.vim",
                "own/pack/p/opt/two/plugin/q.vim",
                "own/plugin/open.vim",
                "here/plugin/bad.vim",
            ] {
                let file = dir.join(file);
                fs::create_dir_all(file.parent().unwrap()).unwrap();
                fs::write(&file, note).unwrap();
            }
            // Another user can write to this one.
            let open = dir.join("own/plugin/open.vim");
            fs::set_permissions(open, fs::Permissions::from_mode(0o666)).unwrap();
            let own = dir.join("own").display().to_string();
            // A name that counts from the current folder is no folder of the user's own.
            let folders = format!("here,.,,{own},{own}/after");
            run(e, format!("set runtimepath={folders} packpath=here,{own}")).unwrap();
            e.load_plugins(&mut io::sink()).unwrap();
            let ran = |e: &crate::Editor| match e.variable(b"g:ran") {
                Some(Value::Text(text)) => String::from_utf8(text).unwrap(),
                _ => String::new(),
            };
            assert_eq!(ran(e), "bcpz");
            assert!(run(e, "sandbox packadd two").is_err());
            assert!(run(e, "sandbox packloadall!").is_err());
            run(e, "packadd ../start/one").unwrap();
            assert_eq!(ran(e), "bcpz");
            run(e, "packadd two").unwrap();
            assert_eq!(ran(e), "bcpzq");
        });
    }
}
