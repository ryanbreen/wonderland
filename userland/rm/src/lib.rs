#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::BufRead;
use std::process::ExitCode;
const HELP: &str = "Usage: rm [OPTION]... FILE...
Remove directory entries. Links are removed without traversing their targets.
  -f --force  Ignore missing files   -d --dir  Allow empty directories
  -i  Ask for each removal   -I  Ask once for recursion or more than three files
  --interactive[=always|once|never]  Choose when to prompt
  -r -R --recursive  Remove trees   -v --verbose  Report removals
  --one-file-system  Stay on the operand device
  --preserve-root[=all]  Protect / and optionally mount points
  --no-preserve-root  Disable root protection
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("interactive", None, Arg::Optional),
    Spec::short_only("always", 'i'),
    Spec::short_only("once", 'I'),
    Spec::new("recursive", Some('r'), Arg::Flag),
    Spec::new("", Some('R'), Arg::Flag),
    Spec::new("dir", Some('d'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("preserve-root", None, Arg::Optional),
    Spec::new("no-preserve-root", None, Arg::Flag),
    Spec::new("one-file-system", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const INTERACTIVE: bu_choice::Choices = &[&["never", "no", "none"], &["once"], &["always", "yes"]];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "rm";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => {
            // The words up to the wrong one may name a file that begins with a dash.
            let (mut right, mut wrong) = (0, args.len());
            while wrong - right > 1 {
                let middle = right + (wrong - right) / 2;
                match bu_opt::getopt_native(OPTIONS, &args[..middle]) {
                    Ok(_) => right = middle,
                    Err(_) => wrong = middle,
                }
            }
            let dashed = args[..wrong].iter().find(|arg| {
                arg.len() > 1
                    && arg.as_bytes()[0] == b'-'
                    && Path::new(arg).symlink_metadata().is_ok()
            });
            if let Some(name) = dashed {
                let short = bu_quote::Style::ShellEscape.quote_bytes(name.as_bytes());
                let hint = format!(
                    "\nTry 'rm ./{}' to remove the file {}.",
                    String::from_utf8_lossy(&short),
                    quote(Path::new(name))
                );
                let mut reason = e;
                reason.push(hint);
                return diag.usage_os(&reason, 1);
            }
            return diag.usage_os(&e, 1);
        }
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut preserve_root = true;
    let mut one_file_system = false;
    let mut all = false;
    let mut recursive = false;
    let mut dir = false;
    let mut verbose = false;
    let mut ask = "default";
    for o in parsed.options {
        match o.name {
            "force" => ask = "force",
            "always" => ask = "always",
            "once" => ask = "once",
            "interactive" => {
                let when = o.value.unwrap_or(OsStr::new("always"));
                ask = match bu_choice::choose("--interactive", when, INTERACTIVE) {
                    Ok("never") if ask == "force" => "force",
                    Ok(when) => when,
                    Err(e) => return diag.usage(e, 1),
                }
            }
            "recursive" | "" => recursive = true,
            "dir" => dir = true,
            "verbose" => verbose = true,
            "one-file-system" => one_file_system = true,
            "preserve-root" => {
                preserve_root = true;
                all = o.value.is_some();
                if let Some(value) = o.value.filter(|&value| value != "all") {
                    let value = quote(Path::new(value));
                    let text = format!("unrecognized --preserve-root argument: {value}");
                    return diag.error(text, 1);
                }
            }
            "no-preserve-root" => {
                if !args
                    .iter()
                    .take_while(|a| *a != "--")
                    .any(|a| a == "--no-preserve-root")
                {
                    return diag.error("you may not abbreviate the --no-preserve-root option", 1);
                }
                preserve_root = false;
                all = false
            }
            _ => {}
        }
    }
    let force = ask == "force";
    if files.is_empty() && !force {
        return diag.usage("missing operand", 1);
    }
    if ask == "once" && (recursive || files.len() > 3) {
        let plural = if files.len() == 1 { "" } else { "s" };
        let how = if recursive { " recursively" } else { "" };
        if !confirm(format!("remove {} argument{plural}{how}", files.len())) {
            return ExitCode::SUCCESS;
        }
    }
    let root = if preserve_root {
        match fs::metadata("/") {
            Ok(m) => Some((m.dev(), m.ino())),
            Err(e) => return diag.error(failure(Path::new("/"), &e), 1),
        }
    } else {
        None
    };
    let mut remover = Remover {
        diag: Diagnostics(name),
        ask,
        guard: matches!(ask, "default" | "once") && bu_sys::isatty_fd(0),
        recursive,
        dir,
        verbose,
        one_file_system,
        root,
        failed: false,
        reports: Default::default(),
    };
    let mut status = ExitCode::SUCCESS;
    for arg in files {
        let bytes = arg.as_bytes();
        let end = bytes
            .iter()
            .rposition(|&b| b != b'/')
            .map_or(bytes.len(), |i| i + 1);
        let path = Path::new(OsStr::from_bytes(&bytes[..end]));
        // Messages keep one of the slashes at the end.
        let shown = Path::new(OsStr::from_bytes(&bytes[..bytes.len().min(end + 1)]));
        // A link with a slash stands for the directory that it leads to.
        let mut through = None;
        let dots = matches!(
            path.as_os_str().as_bytes().rsplit(|&b| b == b'/').next(),
            Some(b"." | b"..")
        );
        if (dots || end < bytes.len()) && !recursive && !dir && Path::new(arg).is_dir() {
            let e = io::ErrorKind::IsADirectory.into();
            status = diag.error(failure(Path::new(arg), &e), 1);
            continue;
        }
        if dots {
            status = diag.error(
                format!(
                    "refusing to remove '.' or '..' directory: skipping {}",
                    quote(Path::new(arg))
                ),
                1,
            );
            continue;
        }
        if end < bytes.len() {
            let error = match fs::symlink_metadata(path) {
                Ok(m) if m.is_dir() => None,
                Ok(m) if m.is_symlink() && fs::metadata(path).is_ok_and(|m| m.is_dir()) => {
                    through = Some(path.join("."));
                    None
                }
                Ok(_) => Some(io::Error::from_raw_os_error(20)),
                Err(e) => Some(e),
            };
            if let Some(e) = error {
                if force && absent(&e) {
                    continue;
                }
                status = diag.error(failure(shown, &e), 1);
                continue;
            }
        }
        if all && recursive && path.file_name().is_some() {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if let Ok(m) = through.as_deref().unwrap_or(path).symlink_metadata() {
                if !parent.metadata().is_ok_and(|p| p.dev() == m.dev()) {
                    status = diag.error(
                        format!(
                            "skipping {}, since it's on a different device\nrm: and --preserve-root=all is in effect",
                            quote(shown)
                        ),
                        1,
                    );
                    continue;
                }
            }
        }
        remover.operand(shown, through.as_deref().unwrap_or(path), through.is_some());
    }
    remover.reports.finish(
        &diag,
        if remover.failed {
            ExitCode::FAILURE
        } else {
            status
        },
    )
}
use bu_sys::{Child, Entry, Status};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};
/// What a file that is not a regular file, a directory, or a link is called in the question.
fn special(mode: u32) -> Option<&'static str> {
    match mode & bu_sys::S_IFMT {
        bu_sys::S_IFIFO => Some("fifo"),
        bu_sys::S_IFSOCK => Some("socket"),
        bu_sys::S_IFBLK => Some("block special file"),
        bu_sys::S_IFCHR => Some("character special file"),
        _ => None,
    }
}
fn quote(p: &Path) -> String {
    bu_quote::diagnostic(p)
}
fn confirm(question: String) -> bool {
    let mut answer = Vec::new();
    write!(io::stderr().lock(), "rm: {question}? ").is_ok()
        && io::stdin().lock().read_until(b'\n', &mut answer).is_ok()
        && bu_answer::is_yes(&answer)
}
struct Remover<'a> {
    diag: Diagnostics<'a>,
    ask: &'a str,
    /// Ask before removing a write-protected entry.
    guard: bool,
    recursive: bool,
    dir: bool,
    verbose: bool,
    one_file_system: bool,
    root: Option<(u64, u64)>,
    failed: bool,
    reports: bu_diag::Reports,
}
/// A directory whose entries are being removed.
struct Level {
    path_len: usize,
    status: Status,
    children: std::vec::IntoIter<Child>,
    /// An entry could not be removed, or a directory in it was declined, so there is no
    /// question about this one. After a file that was declined there is.
    kept: bool,
}
enum Visit {
    /// It is gone, or a file that the user keeps.
    Removed,
    Kept,
    Descend(File, Box<Level>),
}
/// Below the operand, address an entry by name in its open parent.
fn entry<'a>(parent: Option<&'a File>, path: &'a Path, operand: &'a Path) -> Entry<'a> {
    let name = match parent {
        Some(_) => Path::new(path.file_name().unwrap_or_default()),
        None => operand,
    };
    Entry { parent, name }
}
fn id(status: &Status) -> (u64, u64) {
    (status.st_dev, status.st_ino)
}
/// There is nothing to remove, which -f does not mind.
fn absent(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), NotFound | NotADirectory)
}
fn failure(path: &Path, e: &io::Error) -> String {
    format!("cannot remove {}: {}", quote(path), bu_diag::file_error(e))
}
impl Remover<'_> {
    fn report(&mut self, message: String) {
        self.diag.error(message, 1);
        self.failed = true;
    }

    /// Depth first, with names in byte order. Only the deepest directory is
    /// open. Its parent is reached through dot-dot and must be the directory
    /// that was read before, or the rest of the operand is left alone.
    ///
    /// `shown` is the operand's name in messages, and `operand` the one for the system.
    /// The directory that a link leads to loses its contents, and stays.
    fn operand(&mut self, shown: &Path, operand: &Path, through_link: bool) {
        let mut ancestors = std::collections::HashSet::new();
        let mut levels: Vec<Level> = Vec::new();
        let mut open = None;
        let mut path = shown.to_owned();
        let mut kind = 0;
        loop {
            let at = entry(open.as_ref(), &path, operand);
            let stays = through_link && levels.is_empty();
            // To look at each file takes longer than to read the directory.
            // Only questions and the check of the device need more than its kind.
            let is_enough = !matches!(kind, 0 | bu_sys::S_IFDIR)
                && !(self.guard || self.ask == "always" || self.one_file_system);
            let visit = if is_enough {
                let status = Status {
                    st_mode: kind as _,
                    ..Default::default()
                };
                self.remove(at, &path, &status, stays)
                    .map(|_| Visit::Removed)
            } else {
                self.visit(at, &path, &levels, &ancestors, stays)
            };
            let mut kept = match visit {
                Ok(Visit::Removed) => false,
                Ok(Visit::Kept) => true,
                Ok(Visit::Descend(dir, level)) => {
                    open = Some(dir);
                    ancestors.insert(id(&level.status));
                    levels.push(*level);
                    false
                }
                Err(message) => {
                    self.report(message);
                    true
                }
            };
            loop {
                let Some(level) = levels.last_mut() else {
                    return;
                };
                if path.as_os_str().len() > level.path_len {
                    path.pop();
                    if path.as_os_str().len() < level.path_len {
                        path.push("");
                    }
                }
                level.kept |= kept;
                if let Some(child) = level.children.next() {
                    path.push(child.name);
                    kind = child.kind;
                    break;
                }
                let Some(done) = levels.pop() else { return };
                ancestors.remove(&id(&done.status));
                if let Some(parent) = levels.last() {
                    let up = Entry {
                        parent: open.as_ref(),
                        name: Path::new(".."),
                    };
                    let reached = up.open_directory().and_then(|dir| {
                        bu_walk::verify_directory(&dir, id(&parent.status)).map(|()| dir)
                    });
                    match reached {
                        Ok(dir) => open = Some(dir),
                        Err(e) => return self.report(failure(&path, &e)),
                    }
                } else {
                    open = None;
                }
                let stays = through_link && levels.is_empty();
                let at = entry(open.as_ref(), &path, operand);
                kept = done.kept
                    || match self.remove(at, &path, &done.status, stays) {
                        Ok(_) => false,
                        Err(message) => {
                            self.report(message);
                            true
                        }
                    };
            }
        }
    }

    fn visit(
        &mut self,
        at: Entry,
        path: &Path,
        levels: &[Level],
        ancestors: &std::collections::HashSet<(u64, u64)>,
        stays: bool,
    ) -> Result<Visit, String> {
        let error = |e: io::Error| failure(path, &e);
        let status = match at.status() {
            Ok(status) => status,
            Err(e) if self.ask == "force" && absent(&e) => return Ok(Visit::Removed),
            Err(e) => return Err(error(e)),
        };
        if Some(id(&status)) == self.root {
            let q = quote(path);
            let same = match path.as_os_str() == "/" {
                true => "",
                false => " (same as '/')",
            };
            let hint = "use --no-preserve-root to override this failsafe";
            return Err(format!(
                "it is dangerous to operate recursively on {q}{same}\nrm: {hint}"
            ));
        }
        if self.one_file_system
            && levels
                .first()
                .is_some_and(|top| top.status.st_dev != status.st_dev)
        {
            let q = quote(path);
            return Err(format!("skipping {q}, since it's on a different device"));
        }
        let mut contents = None;
        if status.is_dir() {
            if ancestors.contains(&id(&status)) {
                let q = quote(path);
                return Err(format!("cannot remove {q}: directory cycle"));
            }
            if !self.recursive && !self.dir {
                let q = quote(path);
                return Err(format!("cannot remove {q}: Is a directory"));
            }
            // The system is not asked to remove a directory that stays, so see if it is empty.
            // Nor is there a question about one that it would not remove.
            let asks = self.ask == "always" || self.guard;
            if self.recursive || stays || asks {
                let dir = match at.open_directory() {
                    Ok(dir) => dir,
                    Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
                        // rmdir itself checks emptiness without reading children.
                        if self.ask == "always" || self.guard && !at.is_writable() {
                            let q = quote(path);
                            if self.recursive {
                                return Err(error(e));
                            }
                            if !confirm(format!("attempt removal of inaccessible directory {q}")) {
                                return Ok(Visit::Kept);
                            }
                        }
                        return self
                            .take_away(at, path, &status, stays)
                            .map(|()| Visit::Removed)
                            .map_err(|_| error(e));
                    }
                    Err(e) => return Err(error(e)),
                };
                bu_walk::verify_directory(&dir, id(&status)).map_err(error)?;
                let children = bu_sys::children(&dir).map_err(error)?;
                if !self.recursive && !children.is_empty() {
                    return Err(error(io::ErrorKind::DirectoryNotEmpty.into()));
                }
                contents = (!children.is_empty()).then_some((dir, children));
            }
        }
        let Some((dir, children)) = contents else {
            let removed = self.remove(at, path, &status, stays)?;
            return Ok(match removed || !status.is_dir() {
                true => Visit::Removed,
                false => Visit::Kept,
            });
        };
        if self.ask == "always" || self.guard {
            let protected = !at.is_writable();
            let prefix = if protected { "write-protected " } else { "" };
            if (self.ask == "always" || protected)
                && !confirm(format!("descend into {prefix}directory {}", quote(path)))
            {
                return Ok(Visit::Kept);
            }
        }
        // Without search permission neither the entries nor dot-dot can be reached.
        let here = Entry {
            parent: Some(&dir),
            name: Path::new("."),
        };
        if let Err(e) = here.status() {
            for child in children {
                self.report(failure(&path.join(child.name), &e));
            }
            return Ok(Visit::Kept);
        }
        let level = Level {
            path_len: path.as_os_str().len(),
            status,
            children: children.into_iter(),
            kept: false,
        };
        Ok(Visit::Descend(dir, Box::new(level)))
    }

    /// Returns false if the user declined.
    fn remove(
        &mut self,
        at: Entry,
        path: &Path,
        status: &Status,
        stays: bool,
    ) -> Result<bool, String> {
        let directory = status.is_dir();
        if self.ask == "always" || self.guard {
            let protected = !status.is_symlink() && !at.is_writable();
            if self.ask == "always" || protected {
                let kind = if directory {
                    "directory"
                } else if status.is_symlink() {
                    "symbolic link"
                } else if let Some(kind) = special(status.st_mode as u32) {
                    kind
                } else if status.st_size == 0 {
                    "regular empty file"
                } else {
                    "regular file"
                };
                let prefix = if protected { "write-protected " } else { "" };
                if !confirm(format!("remove {prefix}{kind} {}", quote(path))) {
                    return Ok(false);
                }
            }
        }
        self.take_away(at, path, status, stays).map(|()| true)
    }

    /// The system does not remove a directory by a link to it, which is what `stays` tells.
    fn take_away(
        &mut self,
        at: Entry,
        path: &Path,
        status: &Status,
        stays: bool,
    ) -> Result<(), String> {
        let directory = status.is_dir();
        if stays && self.ask == "force" {
            return Ok(());
        }
        if stays {
            return Err(failure(path, &io::Error::from_raw_os_error(20)));
        }
        match at.remove(directory) {
            Err(e) if self.ask == "force" && e.kind() == io::ErrorKind::NotFound => return Ok(()),
            result => result.map_err(|e| failure(path, &e))?,
        }
        if self.verbose {
            let q = quote(path);
            let kind = if directory { "directory " } else { "" };
            self.reports.line(format_args!("removed {kind}{q}"))
        }
        Ok(())
    }
}
