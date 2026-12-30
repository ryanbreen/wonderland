//! What makes and removes files: `ln`, `mkdir`, `mkfifo`, `mktemp`, `rm`, `rmdir`, and `unlink`.
use super::{fail, failed, has, options, path, stopped, value};
use bu_shell::loadable::{
    loadable, run_program, usage, write_out, Bytes, Flow, Loadable, Shell, Unwind,
};
use bu_sys::Entry;
use rm::removal::{self, Problem, Remover};
use std::{io, os::unix::ffi::OsStrExt, path::Path};

fn entry(name: &[u8]) -> Entry<'_> {
    Entry {
        parent: None,
        name: path(name),
    }
}

/// The permissions that `-m` asks for, from those that a new file would have.
fn permissions(shell: &Shell, command: &str, text: &[u8], usual: u32) -> Option<u32> {
    let start = [command.as_bytes(), b": "].concat();
    let mode = if text.first().is_some_and(|b| (b'0'..=b'7').contains(b)) {
        let octal = text.iter().all(|b| (b'0'..=b'7').contains(b));
        let number = std::str::from_utf8(text).ok().filter(|_| octal);
        let number = number.and_then(|text| u32::from_str_radix(text, 8).ok());
        number.filter(|&mode| mode <= 0o7777)
    } else {
        let found = bu_jobs::umask::apply(text, usual, false);
        found
            .map_err(|message| fail(shell, &[&start, &message]))
            .ok()
    };
    if mode.is_none() {
        fail(shell, &[&start, b"invalid file mode: ", text]);
    }
    mode.map(|mode| mode & usual)
}

pub const MKDIR: Loadable = loadable(
    "mkdir",
    mkdir,
    "mkdir [-p] [-m mode] directory [directory ...]",
    "Make directories.",
    "Options:\n\
    \x20 -m MODE  Give a directory these permissions, in octal digits or as chmod\n\
    \x20          takes them, without those that the mask of the shell takes away\n\
    \x20 -p       Make the folders before it too, and be content with one that is there\n\n\
     Exit status:\n\
     0 if each DIRECTORY is there now, and not 0 if not.\n",
);

fn mkdir(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-p] [-m mode] directory [directory ...]";
    let (options, names) = options!(shell, args, b"m:p", LINE);
    if names.is_empty() {
        return Ok(usage(shell, "mkdir", LINE));
    }
    let mut mode = 0o777;
    let asked = value(&options, b'm');
    if let Some(text) = asked {
        match permissions(shell, "mkdir", text, mode) {
            Some(own) => mode = own,
            None => return Ok(1),
        }
    }
    let mut status = 0;
    for name in names {
        let made = entry(name).create_directory(mode);
        let Err(error) = made else { continue };
        if !has(&options, b'p') {
            status = refuse(shell, name, &error);
        } else if path(name).is_dir() {
            if asked.is_some() {
                let mode = mode & !bu_jobs::umask::current();
                let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
                if let Err(error) = std::fs::set_permissions(path(name), mode) {
                    status = refuse(shell, name, &error);
                }
            }
        } else if !make_all(shell, name, mode) {
            status = 1;
        }
    }
    Ok(status)
}

fn refuse(shell: &Shell, name: &[u8], error: &io::Error) -> i32 {
    failed(
        shell,
        &[b"mkdir: cannot create directory `", name, b"'"],
        error,
    )
}

/// Make a directory and those before it.
fn make_all(shell: &Shell, name: &[u8], mode: u32) -> bool {
    for folder in mkdir::chain(path(name)) {
        let folder = folder.as_os_str().as_bytes();
        let made = if folder == name {
            entry(folder).create_directory(mode)
        } else {
            let mask = bu_jobs::umask::current();
            bu_sys::replace_umask(mkdir::mask_before(mask));
            let made = entry(folder).create_directory(0o777);
            bu_sys::replace_umask(mask);
            made
        };
        let Err(error) = made else { continue };
        match std::fs::metadata(path(folder)) {
            Ok(status) if status.is_dir() => {}
            Ok(_) => {
                let reason = b"': file exists but is not a directory";
                fail(shell, &[b"mkdir: `", folder, reason]);
                return false;
            }
            Err(_) => {
                refuse(shell, folder, &error);
                return false;
            }
        }
    }
    true
}

pub const MKFIFO: Loadable = loadable(
    "mkfifo",
    mkfifo,
    "mkfifo [-m mode] fifo_name [fifo_name ...]",
    "Make named pipes.",
    "Options:\n\
    \x20 -m MODE  Give a pipe these permissions, in octal digits or as chmod takes\n\
    \x20          them, without those that the mask of the shell takes away\n\n\
     Exit status:\n\
     0 if each pipe was made, and not 0 if not.\n",
);

fn mkfifo(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-m mode] fifo_name [fifo_name ...]";
    let (options, names) = options!(shell, args, b"m:", LINE);
    if names.is_empty() {
        return Ok(usage(shell, "mkfifo", LINE));
    }
    let mut mode = 0o666;
    if let Some(text) = value(&options, b'm') {
        match permissions(shell, "mkfifo", text, mode) {
            Some(own) => mode = own,
            None => return Ok(1),
        }
    }
    let mut status = 0;
    for name in names {
        if let Err(error) = entry(name).make_node(bu_sys::S_IFIFO | mode, 0) {
            let subject = [b"mkfifo: cannot create FIFO `", &name[..], b"'"];
            status = failed(shell, &subject, &error);
        }
    }
    Ok(status)
}

pub const RMDIR: Loadable = loadable(
    "rmdir",
    rmdir,
    "rmdir directory ...",
    "Remove empty directories.",
    "Exit status:\n\
     0 if each DIRECTORY is gone, and 1 if not.\n",
);

fn rmdir(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    // Two hyphens are a name here.
    if args.get(1).is_none_or(|word| word != b"--") {
        options!(shell, args, b"", "directory ...");
    }
    let mut status = 0;
    for name in &args[1..] {
        if let Err(error) = entry(name).remove(true) {
            status = failed(shell, &[b"rmdir: ", name], &error);
        }
    }
    Ok(status)
}

pub const UNLINK: Loadable = loadable(
    "unlink",
    unlink,
    "unlink name",
    "Remove one name of a file.",
    "There are no options, and nothing behind NAME is looked at.\n\n\
     Exit status:\n\
     0 if the name is gone, and 1 if not.\n",
)
.plain();

fn unlink(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let Some(name) = args.get(1) else {
        return Ok(usage(shell, "unlink", "name"));
    };
    Ok(match entry(name).remove(false) {
        Ok(()) => 0,
        Err(error) => failed(shell, &[b"unlink: ", name, b": cannot unlink"], &error),
    })
}

pub const LN: Loadable = loadable(
    "ln",
    ln,
    "ln [-fhns] file1 [file2] OR ln [-fhns] file ... directory",
    "Give files another name.",
    "With one FILE, its new name is in the current folder. If the last operand is a\n\
     directory, the new names are there.\n\n\
     Options:\n\
    \x20 -f  Remove a file that has the new name first\n\
    \x20 -h  Do not follow a link to a directory as the last operand\n\
    \x20 -n  The same as -h\n\
    \x20 -s  Make symbolic links\n\n\
     Exit status:\n\
     0 if each link was made, and not 0 if not.\n",
);

fn ln(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-fhns] file1 [file2] OR ln [-fhns] file ... directory";
    let (options, words) = options!(shell, args, b"fhns", LINE);
    let symbolic = has(&options, b's');
    let force = has(&options, b'f');
    // The last part of a name with a slash at its end is empty here.
    let tail = |name: &[u8]| {
        let slash = name.iter().rposition(|&b| b == b'/');
        name[slash.map_or(0, |slash| slash + 1)..].to_vec()
    };
    let stays =
        |target: &[u8]| (has(&options, b'n') || has(&options, b'h')) && path(target).is_symlink();
    match words {
        [] => Ok(usage(shell, "ln", LINE)),
        [one] => {
            let new = [&b"./"[..], &tail(one)].concat();
            Ok(link(shell, one, &new, symbolic, force))
        }
        [one, target] => {
            let mut new = target.clone();
            if !stays(target) && path(target).is_dir() {
                if !new.ends_with(b"/") {
                    new.push(b'/');
                }
                new.extend(tail(one));
            }
            Ok(link(shell, one, &new, symbolic, force))
        }
        [all @ .., target] => {
            match std::fs::metadata(path(target)) {
                Err(error) => return Ok(failed(shell, &[b"ln: ", target], &error)),
                Ok(_) if stays(target) => {
                    let error = io::ErrorKind::NotADirectory.into();
                    return Ok(failed(shell, &[b"ln: ", target], &error));
                }
                Ok(status) if !status.is_dir() => return Ok(usage(shell, "ln", LINE)),
                Ok(_) => {}
            }
            let mut status = 0;
            for one in all {
                let slash: &[u8] = if target.ends_with(b"/") { b"" } else { b"/" };
                let new = [&target[..], slash, &tail(one)].concat();
                status += link(shell, one, &new, symbolic, force);
            }
            // As many as could not be made.
            Ok(status.min(255))
        }
    }
}

fn link(shell: &Shell, from: &[u8], new: &[u8], symbolic: bool, force: bool) -> i32 {
    if !symbolic {
        // A link to a file can get another name itself, but one to nothing or to a folder not.
        match std::fs::metadata(path(from)) {
            Err(error) => return failed(shell, &[b"ln: ", from], &error),
            Ok(status) if status.is_dir() => {
                return fail(shell, &[b"ln: ", from, b": Is a directory"])
            }
            Ok(_) => {}
        }
    }
    let create = |to: &Path| {
        let to = Entry {
            parent: None,
            name: to,
        };
        if symbolic {
            to.symlink(path(from).as_os_str())
        } else {
            entry(from).link_to(&to)
        }
    };
    let to = path(new);
    let mut made = create(to);
    let there = made
        .as_ref()
        .is_err_and(|error| error.kind() == io::ErrorKind::AlreadyExists);
    if there && force {
        let unlinked =
            |error: &io::Error| failed(shell, &[b"ln: ", new, b": cannot unlink"], error);
        let old = match std::fs::symlink_metadata(to) {
            Ok(old) if old.is_dir() => return unlinked(&io::ErrorKind::IsADirectory.into()),
            Ok(old) => old,
            Err(error) => return unlinked(&error),
        };
        // What a symbolic link names is found from the folder of the link. The other name of one
        // leads there too.
        let folder = to.parent().filter(|_| symbolic).unwrap_or(Path::new(""));
        let leads = symbolic || path(from).is_symlink();
        if ln::replace::loses(&folder.join(path(from)), to, &old, leads) {
            return fail(
                shell,
                &[b"ln: `", from, b"' and `", new, b"' are the same file"],
            );
        }
        made = ln::replace::staged(to, create, |temp| std::fs::rename(temp, to));
        if let Err(error) = &made {
            if error.kind() == io::ErrorKind::PermissionDenied {
                return unlinked(error);
            }
        }
    }
    match made {
        Ok(()) => 0,
        Err(error) => failed(shell, &[b"ln: cannot link ", new, b" to ", from], &error),
    }
}

pub const MKTEMP: Loadable = loadable(
    "mktemp",
    mktemp,
    "mktemp [-d] [-q] [-t prefix] [-u] [-v varname] [template] ...",
    "Make files or directories with new names, and print the names.",
    "At least six X at the end of TEMPLATE become letters and digits. Without one, the\n\
     name is in the folder of TMPDIR, or in /tmp, and starts with shtmp. Only the\n\
     user can read or write the file.\n\n\
     Options:\n\
    \x20 -d         Make directories\n\
    \x20 -q         Write no message if one cannot be made\n\
    \x20 -t PREFIX  Start the name in the folder of TMPDIR with PREFIX\n\
    \x20 -u         Print a name that is free, and make nothing\n\
    \x20 -v NAME    Give the last name to the variable NAME too\n\n\
     Exit status:\n\
     0 if each could be made, and not 0 if not.\n",
);

fn mktemp(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    const LINE: &str = "[-d] [-q] [-t prefix] [-u] [-v varname] [template] ...";
    let (options, words) = options!(shell, args, b"dqt:uv:", LINE);
    let directory = has(&options, b'd');
    let variable = value(&options, b'v');
    if let Some(name) = variable {
        if !shell.check_name("mktemp", name) {
            return Ok(1);
        }
        let own = shell.follow(name).0;
        if shell.with_variable(&own, |own| own.readonly) == Some(true) {
            return Ok(fail(shell, &[b"mktemp: ", name, b": readonly variable"]));
        }
    }
    let usual;
    let mut templates = words;
    if words.is_empty() {
        let folder = shell.value(b"TMPDIR").filter(|folder| {
            let usable = |own: &[u8]| !own.is_empty() && path(own).is_dir();
            usable(folder) && entry(folder).is_writable()
        });
        let mut template = folder.unwrap_or_else(|| b"/tmp".to_vec());
        template.push(b'/');
        template.extend_from_slice(value(&options, b't').unwrap_or(b"shtmp"));
        template.extend_from_slice(b".XXXXXX");
        usual = [template];
        templates = &usual;
    }
    let mut status = 0;
    let mut last = None;
    for template in templates {
        let Some(name) = make_temporary(template, directory, has(&options, b'u')) else {
            status = 1;
            if !has(&options, b'q') {
                let kind: &[u8] = if directory { b"directory" } else { b"file" };
                // The place that the letters have is not a part of the name of a prefix.
                let shown = match (words.is_empty(), value(&options, b't')) {
                    (true, Some(prefix)) => prefix,
                    _ => template,
                };
                fail(shell, &[b"mktemp: ", shown, b": cannot create ", kind]);
            }
            continue;
        };
        status |= write_out(shell, b"mktemp", &[&name[..], b"\n"].concat())?;
        last = Some(name);
    }
    if let (Some(variable), Some(name)) = (variable, last) {
        if !shell.try_assign(variable, name)? {
            status = 1;
        }
    }
    Ok(status)
}

fn make_temporary(template: &[u8], directory: bool, dry: bool) -> Option<Bytes> {
    let start = template.strip_suffix(b"XXXXXX")?;
    for _ in 0..1000 {
        let name = [start, &mktemp::letters(6).ok()?].concat();
        let made = if dry {
            match std::fs::symlink_metadata(path(&name)) {
                Ok(_) => Err(io::ErrorKind::AlreadyExists.into()),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    let folder = path(&name).parent()?;
                    (folder.as_os_str().is_empty() || folder.is_dir()).then_some(())?;
                    Ok(())
                }
                Err(error) => Err(error),
            }
        } else if directory {
            entry(&name).create_directory(0o700)
        } else {
            entry(&name).create_new(0o600).map(drop)
        };
        match made {
            Ok(()) => return Some(name),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

pub const RM: Loadable = loadable(
    "rm",
    rm,
    "rm [-rf] file ...",
    "Remove files.",
    "Nothing is asked, also not about a file that nobody can write to. The root\n\
     directory always stays, and so does a FILE that ends in . or .. as a name.\n\n\
     Options:\n\
    \x20 -f  Write no messages, and end well also if a FILE is not there\n\
    \x20 -i  Leave everything to /bin/rm, which asks\n\
    \x20 -r  Remove directories, and first what they contain\n\
    \x20 -R  The same as -r\n\n\
     Exit status:\n\
     0 if each FILE is gone, and not 0 if not. With -f, 0 but for those that always stay.\n",
);

fn rm(shell: &mut Shell, args: &[Bytes]) -> Flow<i32> {
    let (options, names) = options!(shell, args, b"Rfir", "[-rf] file ...");
    if has(&options, b'i') {
        let program = [&b"/bin/rm"[..]].map(Bytes::from);
        let words = program.into_iter().chain(args[1..].iter().cloned());
        return run_program(shell, words.collect());
    }
    let force = has(&options, b'f');
    if names.is_empty() {
        if !force {
            usage(shell, "rm", "[-rf] file ...");
        }
        return Ok((!force).into());
    }
    let mut remover = Remover {
        host: Work {
            shell,
            silent: force,
            failed: false,
            refused: false,
        },
        ask: if force { "force" } else { "never" },
        guard: false,
        recursive: has(&options, b'r') || has(&options, b'R'),
        dir: false,
        one_file_system: false,
        keeps_mounts: false,
        through_links: false,
        root: removal::root().ok(),
    };
    for name in names {
        match remover.operand(path(name).as_os_str()) {
            Ok(()) => {}
            Err(End::Stopped) => return Ok(stopped(remover.host.shell)),
            Err(End::Unwound(unwind)) => return Err(unwind),
        }
    }
    let Work {
        failed, refused, ..
    } = remover.host;
    Ok((refused || failed && !force).into())
}

/// Removing in the process of the shell.
struct Work<'a> {
    shell: &'a mut Shell,
    silent: bool,
    failed: bool,
    /// An operand is the root directory, or a folder that the work goes on in.
    refused: bool,
}

/// What ends the work: a signal, or the action of one.
enum End {
    Stopped,
    Unwound(Unwind),
}

impl removal::Host for Work<'_> {
    type End = End;
    fn goes_on(&mut self) -> Result<(), End> {
        match self.shell.works_on() {
            Ok(true) => Ok(()),
            Ok(false) => Err(End::Stopped),
            Err(unwind) => Err(End::Unwound(unwind)),
        }
    }
    fn failed(&mut self, name: &Path, why: &Problem) {
        let start = [b"rm: ", name.as_os_str().as_bytes()];
        let reason: &[u8] = match why {
            Problem::System(error) => {
                self.failed = true;
                if !self.silent {
                    failed(self.shell, &start, error);
                }
                return;
            }
            Problem::Root => b": the root directory stays",
            Problem::Dots => b": the folders . and .. stay",
            _ => b": it stays",
        };
        self.refused = true;
        fail(self.shell, &[start[0], start[1], reason]);
    }
    /// The reason for what stays in a directory is that for the directory too.
    fn stays(&mut self, name: &Path, why: &Problem) {
        if let Problem::System(_) = why {
            self.failed(name, why);
        }
    }
}
