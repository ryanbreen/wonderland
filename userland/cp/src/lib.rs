#![forbid(unsafe_code)]
use bu_choice::{choose, Choices};
use bu_copy::{
    trimmed, Engine, Follow, Operation, Options, Overwrite, OwnershipError, Preserve, Replacing, Sparse,
    Xattr,
};
use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Spec};
use bu_sys::signal;
use std::io::BufRead;
use std::{
    fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
};

const SPARSE: Choices = &[&["never"], &["auto"], &["always"]];
const REFLINK: Choices = &[&["auto"], &["always"], &["never"]];
const PRESERVE: Choices = &[
    &["mode"],
    &["timestamps"],
    &["ownership"],
    &["links"],
    &["context"],
    &["xattr"],
    &["all"],
];
const COMMON: [Spec; 11] = [
    Spec::new("debug", None, Arg::Flag),
    Spec::new("backup", None, Arg::Optional),
    Spec::short_only("b", 'b'),
    Spec::new("suffix", Some('S'), Arg::Required),
    Spec::new("target-directory", Some('t'), Arg::Required),
    Spec::new("no-target-directory", Some('T'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("context", None, Arg::Optional),
    Spec::short_only("Z", 'Z'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
const REPLACE: [Spec; 6] = [
    Spec::new("interactive", Some('i'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("no-clobber", Some('n'), Arg::Flag),
    Spec::new("update", None, Arg::Optional),
    Spec::short_only("u", 'u'),
    Spec::new("strip-trailing-slashes", None, Arg::Flag),
];
const COPY: [Spec; 20] = [
    Spec::new("keep-directory-symlink", None, Arg::Flag),
    Spec::new("attributes-only", None, Arg::Flag),
    Spec::new("copy-contents", None, Arg::Flag),
    Spec::new("link", Some('l'), Arg::Flag),
    Spec::new("symbolic-link", Some('s'), Arg::Flag),
    Spec::new("archive", Some('a'), Arg::Flag),
    Spec::new("recursive", Some('R'), Arg::Flag),
    Spec::short_only("r", 'r'),
    Spec::new("parents", None, Arg::Flag),
    Spec::new("preserve", None, Arg::Optional),
    Spec::short_only("p", 'p'),
    Spec::new("no-preserve", None, Arg::Required),
    Spec::new("no-dereference", Some('P'), Arg::Flag),
    Spec::new("dereference", Some('L'), Arg::Flag),
    Spec::short_only("H", 'H'),
    Spec::short_only("d", 'd'),
    Spec::new("sparse", None, Arg::Required),
    Spec::new("reflink", None, Arg::Optional),
    Spec::new("remove-destination", None, Arg::Flag),
    Spec::new("one-file-system", Some('x'), Arg::Flag),
];
const INSTALL: [Spec; 11] = [
    Spec::new("strip", Some('s'), Arg::Flag),
    Spec::new("strip-program", None, Arg::Required),
    Spec::short_only("c", 'c'),
    Spec::new("directory", Some('d'), Arg::Flag),
    Spec::new("mode", Some('m'), Arg::Required),
    Spec::new("owner", Some('o'), Arg::Required),
    Spec::new("group", Some('g'), Arg::Required),
    Spec::short_only("D", 'D'),
    Spec::new("compare", Some('C'), Arg::Flag),
    Spec::new("preserve-timestamps", Some('p'), Arg::Flag),
    Spec::new("preserve-context", None, Arg::Flag),
];
fn quote(p: &Path) -> String {
    bu_quote::diagnostic(p)
}
thread_local! {
    static REPORTS:std::cell::RefCell<bu_diag::Reports>=Default::default();
}
fn report(src: &Path, dst: &Path, backup: Option<&Path>, action: bu_copy::Action) {
    let suffix = backup
        .map(|p| format!(" (backup: {})", quote(p)))
        .unwrap_or_default();
    REPORTS.with_borrow_mut(|reports| {
        let prefix = match action {
            bu_copy::Action::Rename => "renamed ",
            bu_copy::Action::Exchange => {
                return reports.line(format_args!("exchanged {} <-> {}", quote(src), quote(dst)))
            }
            bu_copy::Action::Copy => "",
            bu_copy::Action::Parent => {
                return reports.bytes(&[
                    src.as_os_str().as_encoded_bytes(),
                    b" -> ",
                    dst.as_os_str().as_encoded_bytes(),
                    b"\n",
                ])
            }
            bu_copy::Action::CrossDevice => "copied ",
            bu_copy::Action::CrossDirectory => {
                return reports.line(format_args!("created directory {}", quote(dst)));
            }
            bu_copy::Action::Removed => {
                return reports.line(format_args!("removed {}", quote(dst)));
            }
            bu_copy::Action::RemovedDirectory => {
                return reports.line(format_args!("removed directory {}", quote(dst)));
            }
            bu_copy::Action::Skipped => {
                return reports.line(format_args!("skipped {}", quote(dst)));
            }
            bu_copy::Action::Method { zeros } => {
                let detection = if zeros { "zeros" } else { "no" };
                return reports.line(format_args!(
                    "copy offload: no, reflink: no, sparse detection: {detection}"
                ));
            }
        };
        reports.line(format_args!(
            "{prefix}{} -> {}{suffix}",
            quote(src),
            quote(dst)
        ));
    })
}
fn preserve(
    opts: &mut Options,
    context: &mut bool,
    list: &str,
    enable: bool,
) -> Result<(), String> {
    let p = &mut opts.preserve;
    let option = if enable {
        "--preserve"
    } else {
        "--no-preserve"
    };
    for part in list.split(',') {
        match choose(option, part, PRESERVE)? {
            "mode" => (p.mode, opts.default_mode) = (enable, !enable),
            "ownership" => p.ownership = enable,
            "timestamps" => p.timestamps = enable,
            "links" => p.links = enable,
            "xattr" if enable => p.xattr = Xattr::Require,
            "xattr" => p.xattr = Xattr::No,
            "context" => *context = enable,
            _ => {
                let xattr = p.xattr;
                *p = if enable {
                    Preserve::ALL
                } else {
                    Preserve::default()
                };
                // -a stays quiet, and an explicit "xattr" still fails.
                if enable && xattr != Xattr::No {
                    p.xattr = xattr;
                }
                opts.default_mode = !enable;
            }
        }
    }
    Ok(())
}

#[derive(Default)]
struct Install {
    directory: bool,
    strip: bool,
    leading: bool,
    mode: Option<u32>,
    /// What the same option asks of a directory.
    made: Option<chown::Made>,
    owner: Option<u32>,
    group: Option<u32>,
}
/// What install was asked for, which it looks at once the names are known to be right.
#[derive(Default)]
struct Asked<'a> {
    mode: Option<&'a std::ffi::OsStr>,
    owner: Option<&'a std::ffi::OsStr>,
    group: Option<&'a std::ffi::OsStr>,
}
impl Install {
    fn settle(
        &mut self,
        asked: &Asked,
        opts: &mut Options,
        d: &Diagnostics,
    ) -> Result<(), ExitCode> {
        if let Some(mode) = asked.mode {
            let text = mode.to_str();
            let Some((text, bits)) = text.and_then(|s| Some((s, chown::mode(s, 0, false, 0)?)))
            else {
                return Err(d.error(format!("invalid mode {}", bu_quote::locale(mode)), 1));
            };
            (self.mode, self.made) = (Some(bits), chown::Made::new(text, 0, 0));
        }
        if self.strip {
            opts.strip.get_or_insert_with(|| "strip".into());
        } else if opts.strip.take().is_some() {
            let text = "ignoring --strip-program option as -s option was not specified";
            d.error(format!("WARNING: {text}"), 0);
        }
        if opts.compare && opts.preserve.timestamps {
            let text = "options --compare (-C) and --preserve-timestamps are mutually exclusive";
            return Err(d.usage(text, 1));
        }
        if opts.compare && self.strip {
            let text = "options --compare (-C) and --strip are mutually exclusive";
            return Err(d.usage(text, 1));
        }
        if opts.compare && self.bits() & 0o7000 != 0 {
            opts.compare = false;
            let text =
                "the --compare (-C) option is ignored when you specify a mode with non-permission bits";
            d.error(text, 0);
        }
        if let Some(owner) = asked.owner {
            let invalid =
                |why| d.error(format!("invalid user {}{why}", bu_quote::diagnostic(owner)), 1);
            self.owner = Some(chown::user(owner).map_err(invalid)?.0);
        }
        if let Some(group) = asked.group {
            let invalid =
                |why| d.error(format!("invalid group {}{why}", bu_quote::diagnostic(group)), 1);
            self.group = Some(chown::group(group).map_err(invalid)?);
        }
        opts.operation = Operation::Install {
            mode: self.bits(),
            owner: self.owner,
            group: self.group,
        };
        Ok(())
    }
    fn bits(&self) -> u32 {
        self.mode.unwrap_or(0o755)
    }
    /// Or what kept it from being made, and why.
    fn mkdir<'p>(&self, path: &'p Path, verbose: bool) -> Result<(), (&'p Path, io::Error)> {
        let path = chown::before_dots(path);
        let here = |e| (path, e);
        if path.as_os_str().is_empty() {
            return match self.directory {
                true => Err(here(io::ErrorKind::NotFound.into())),
                false => Ok(()),
            };
        }
        // With a slash at its end, the name of a link means where the link leads.
        let bare = |path: &'p Path| path.components().as_path();
        // A dot is there as soon as the directory that it is in.
        let path = match path.as_os_str().as_bytes().ends_with(b"/.") {
            true => bare(path),
            false => path,
        };
        let before = path.is_dir();
        let mut old = before;
        let mut missing = Vec::new();
        for p in path.ancestors() {
            if p.as_os_str().is_empty() || p.is_dir() {
                break;
            }
            missing.push(p);
        }
        let mut fresh = None;
        for p in missing.into_iter().rev() {
            // The system does not apply the umask where a default access control list
            // decides, and one can give a parent less than its mode.
            let parent = p != path || !self.directory;
            let umask = bu_sys::replace_umask(0);
            let mode = if parent { 0o755 } else { 0o700 };
            let made = match parent {
                true => fs::DirBuilder::new().mode(mode).create(p),
                false => chown::Fresh::make(p, mode).map(|made| fresh = Some(made)),
            };
            bu_sys::replace_umask(umask);
            match made {
                // Another program was faster.
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        && bare(p).symlink_metadata().is_ok_and(|found| found.is_dir()) =>
                {
                    old |= p == path;
                    continue;
                }
                // A link in the way leads to no directory.
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        && !parent
                        && bare(p).is_symlink() =>
                {
                    match p.metadata() {
                        Err(e) if e.kind() != io::ErrorKind::NotADirectory => {
                            return Err(here(Step::Mode(e).into()))
                        }
                        _ => return Err(here(e)),
                    }
                }
                made => made.map_err(|e| chown::unmade(p, p == path && self.directory, e))?,
            }
            if verbose {
                REPORTS.with_borrow_mut(|reports| {
                    reports.line(format_args!("install: creating directory {}", quote(p)))
                })
            }
        }
        if self.directory {
            // A link to a directory that was there is followed, and none that has come since.
            let (parent, name) = (None, if before { path } else { bare(path) });
            let at = fresh.as_ref().map(chown::Fresh::entry);
            let at = at.unwrap_or(bu_sys::Entry { parent, name });
            let found = bu_sys::Found::open(at, before).map_err(here)?;
            let now = found.look().map_err(here)?;
            if !now.is_dir() {
                return Err(here(io::ErrorKind::NotADirectory.into()));
            }
            // Whoever may not change a directory can still ask for what it is.
            let given = self.owner.is_none_or(|owner| owner == now.uid)
                && self.group.is_none_or(|group| group == now.gid);
            if !given {
                found
                    .chown(self.owner, self.group)
                    .map_err(|e| here(Step::Ownership(e).into()))?
            }
            let now = found.look().map_err(here)?.mode & 0o7777;
            let bits = match self.made {
                Some(made) if old => made.again(now),
                Some(made) => made.full(now),
                None => 0o755,
            };
            if bits != now {
                found.set_mode(bits).map_err(|e| here(Step::Mode(e).into()))?;
            }
        }
        Ok(())
    }
}

/// Breenix keeps its first wording for a refused owner or group.
const NAMES_OWNERSHIP: bool = cfg!(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "freebsd"
));

/// What was refused once the directory was there.
#[derive(Debug)]
enum Step {
    Ownership(io::Error),
    Mode(io::Error),
}
impl Step {
    fn reason(&self) -> &io::Error {
        match self {
            Self::Ownership(e) | Self::Mode(e) => e,
        }
    }
}
impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.reason().fmt(f)
    }
}
impl std::error::Error for Step {}
impl From<Step> for io::Error {
    fn from(step: Step) -> Self {
        Self::new(step.reason().kind(), step)
    }
}
fn ownership(e: &io::Error) -> Option<&io::Error> {
    e.get_ref()?.downcast_ref::<OwnershipError>().map(|e| &e.0)
}
fn step(e: &io::Error) -> Option<&Step> {
    e.get_ref()?.downcast_ref()
}

/// The last part of a name, if it is `.` or `..`.
fn dots(name: &std::ffi::OsStr) -> Option<&'static str> {
    let mut parts = name.as_encoded_bytes().rsplit(|&b| b == b'/');
    match parts.find(|part| !part.is_empty()) {
        Some(b".") => Some("."),
        Some(b"..") => Some(".."),
        _ => None,
    }
}

fn slashed(name: &Path) -> bool {
    name.as_os_str().as_bytes().ends_with(b"/")
}

fn help(name: &str) -> String {
    let extra = match name {
        "cp" => {
            "  -a, --archive  Copy trees with links and attributes intact
  -r, -R, --recursive  Descend into directories
  -l, --link  Create hard links
  -s, --symbolic-link  Create symbolic links
  --attributes-only  Leave existing file contents intact
  --copy-contents  Read special files when copying trees
  -H -L -P  Follow argument links, all links or no links
  -d  Keep symbolic and hard links
  -p, --preserve[=LIST]  Keep mode, ownership, and timestamps by default;\n                      LIST can also name links, xattr, or all
  --no-preserve=LIST  Exclude named attributes
  --parents  Append source paths to the target directory
  --sparse=WHEN  Seek over zeros (always, auto, never)
  --reflink[=WHEN]  Let the two share their data where the system does so
                      (auto) or not at all (never)
  --remove-destination  Unlink the old output before creating a file
  --keep-directory-symlink  Copy a directory into the one that a link of its
                      name leads to
  -x, --one-file-system  Stay on the source filesystem\n"
        }
        "install" => {
            "  -d, --directory  Create directories instead of copying
  -D  Create missing leading directories
  -c  Use the default copy behavior
  --preserve-context  Request source labels (unavailable)
  -m, --mode=MODE  Set permissions (default 755)
  -o, --owner=USER  Set owner
  -g, --group=GROUP  Set group
  -s, --strip  Take the symbols out of installed programs
  --strip-program=PROGRAM  Use PROGRAM for that instead of strip
  -C, --compare  Leave equivalent files alone
  -p, --preserve-timestamps  Keep source times\n"
        }
        _ => {
            "  --no-copy  Require a rename
  --exchange  Give the two files each other's names\n"
        }
    };
    let replace = if name == "install" {
        ""
    } else {
        "  -i, --interactive  Ask before replacement
  -f, --force  Force replacement
  -n, --no-clobber  Keep existing files
  -u, --update[=WHEN]  Replace only older files by default
  --strip-trailing-slashes  Trim source names\n"
    };
    format!(
        "Usage: {name} [OPTION]... SOURCE... DEST
{name} files at DEST or use -t DIRECTORY before sources.
{extra}{replace}  -b, --backup[=CONTROL]  Save replaced files
  -S, --suffix=TEXT  Select the simple backup suffix
  -t, --target-directory=DIR  Put all outputs in DIR
  -T, --no-target-directory  Use DEST literally
  -v, --verbose  Report completed operations
  --debug  Also report how files are copied
  -Z, --context[=LABEL]  Request security labeling (unavailable)
  --help  Show usage
  --version  Show release\n"
    )
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("cp", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let status = execute(name, version, argv);
    end_without_reader();
    REPORTS.take().finish(&Diagnostics(name), status)
}
fn has_lost_reader() -> bool {
    REPORTS.with_borrow(bu_diag::Reports::has_lost_reader)
}
/// End as a program does that writes to a pipe that nobody reads. With -v that waits until
/// no file is half done, and no directory.
fn end_without_reader() {
    if has_lost_reader() {
        // A caller that ignores the signal gets all of the copy, and an error at the end.
        let _ = bu_sys::default_sigpipe();
        let _ = bu_sys::process::kill(std::process::id() as i32, signal::SIGPIPE);
    }
}
fn execute(name: &str, version: &str, argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let d = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return d.error(e, 1);
    }
    let moving = name == "mv";
    let installing = name == "install";
    let mut opts = match name {
        "mv" => Options::moving(),
        "install" => Options::install(),
        _ => Options::default(),
    };
    let mut table = Vec::from(COMMON);
    if !installing {
        table.extend(REPLACE)
    }
    if moving {
        table.push(Spec::new("no-copy", None, Arg::Flag));
        table.push(Spec::new("exchange", None, Arg::Flag))
    } else if installing {
        table.splice(1..1, INSTALL);
    } else {
        table.extend(COPY)
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(&table, &args) {
        Ok(p) => p,
        Err(e) => return d.usage_os(&e, 1),
    };
    let mut install = Install::default();
    let mut asked = Asked::default();
    let (mut verbose, mut parents, mut literal, mut strip) = (false, false, false, false);
    let mut replacing = Replacing::default();
    let mut context = false;
    let (mut target, mut follow) = (None, None);
    for o in parsed.options {
        let val = match o.name {
            "mode" | "owner" | "group" | "backup" | "suffix" | "target-directory" | "context"
            | "strip-program" => None,
            _ => match o.value {
                None => None,
                Some(v) => match v.to_str() {
                    Some(s) => Some(s),
                    None => {
                        return d.error(
                            format!(
                                "invalid argument {} for '--{}'",
                                bu_quote::locale(v),
                                o.name
                            ),
                            1,
                        )
                    }
                },
            },
        };
        let s = val.unwrap_or("");
        match o.name {
            "help" => return d.help(&help(name), 0),
            "version" => return d.version(version, 0),
            "archive" => {
                opts.recursive = true;
                follow = Some(Follow::Physical);
                let required = opts.preserve.xattr == Xattr::Require;
                opts.preserve = Preserve::ALL;
                opts.preserve.xattr = if required {
                    Xattr::Require
                } else {
                    Xattr::Quiet
                };
                opts.default_mode = false;
            }
            "recursive" | "r" => opts.recursive = true,
            "no-dereference" => follow = Some(Follow::Physical),
            "dereference" => follow = Some(Follow::Logical),
            "H" => follow = Some(Follow::Arguments),
            "d" => {
                follow = Some(Follow::Physical);
                opts.preserve.links = true
            }
            "p" | "preserve" | "no-preserve" => {
                if let Err(e) = preserve(
                    &mut opts,
                    &mut context,
                    val.unwrap_or("mode,ownership,timestamps"),
                    o.name != "no-preserve",
                ) {
                    return d.usage(e, 1);
                }
            }
            "parents" => parents = true,
            "c" => (),
            "preserve-context" => {
                d.error(
                    "WARNING: ignoring --preserve-context; this kernel is not SELinux-enabled",
                    0,
                );
            }
            "copy-contents" => opts.copy_contents = true,
            "link" | "symbolic-link" | "attributes-only" => {
                let op = match o.name {
                    "link" => Operation::HardLink,
                    "symbolic-link" => Operation::SymbolicLink,
                    _ => Operation::AttributesOnly,
                };
                let link = |op| matches!(op, Operation::HardLink | Operation::SymbolicLink);
                if link(op) && link(opts.operation) && opts.operation != op {
                    return d.usage("cannot make both hard and symbolic links", 1);
                }
                // A link has no contents that --attributes-only could leave out.
                if !link(opts.operation) {
                    opts.operation = op;
                }
            }
            "strip-trailing-slashes" => strip = true,
            "sparse" => {
                opts.sparse = match choose("--sparse", s, SPARSE) {
                    Ok("always") => Sparse::Always,
                    Ok("never") => Sparse::Never,
                    Ok(_) => Sparse::Auto,
                    Err(e) => return d.usage(e, 1),
                }
            }
            "reflink" => match choose("--reflink", val.unwrap_or("always"), REFLINK) {
                Ok(when) => (opts.clone, opts.apart) = (when == "always", when == "never"),
                Err(e) => return d.usage(e, 1),
            },
            "force" => {
                opts.force = true;
                if moving {
                    replacing.force()
                }
            }
            "interactive" => replacing.interactive(),
            "no-clobber" => replacing.no_clobber(),
            "u" | "update" => {
                if let Err(e) = replacing.update(val) {
                    return d.usage(e, 1);
                }
            }
            "verbose" => verbose = true,
            "debug" => (verbose, opts.debug) = (true, true),
            "no-target-directory" => literal = true,
            "target-directory" => {
                if target.replace(Path::new(o.value.unwrap())).is_some() {
                    return d.error("multiple target directories specified", 1);
                }
            }
            "backup" | "b" => replacing.backup(o.value),
            "suffix" => replacing.suffix(o.value),
            "remove-destination" => opts.remove_destination = true,
            "one-file-system" => opts.one_file_system = true,
            "no-copy" => opts.rename_only = true,
            "exchange" => opts.exchange = true,
            "keep-directory-symlink" => opts.keep_directory_symlink = true,
            "mode" => asked.mode = o.value,
            "owner" => asked.owner = o.value,
            "group" => asked.group = o.value,
            "strip" => install.strip = true,
            "strip-program" => opts.strip = o.value.map(std::ffi::OsString::from),
            "directory" => install.directory = true,
            "D" => install.leading = true,
            "compare" => opts.compare = true,
            "preserve-timestamps" => opts.preserve.timestamps = true,
            "Z" | "context" => {
                if o.value.is_some() {
                    d.error(
                        "warning: ignoring --context; it requires an SELinux-enabled kernel",
                        0,
                    );
                }
            }
            _ => unreachable!(),
        }
    }
    if verbose {
        let mut now = signal::Sigaction::default();
        let known = signal::sigaction(signal::SIGPIPE, None, Some(&mut now));
        if let Err(e) = known.and_then(|()| bu_sys::ignore_sigpipe()) {
            return d.error(e, 1);
        }
        if now.handler != signal::SIG_IGN {
            opts.stop = Some(has_lost_reader);
        }
        opts.report = Some(report);
    }
    if opts.clone && opts.sparse != Sparse::Auto {
        return d.usage("--reflink can be used only with --sparse=auto", 1);
    }
    if context {
        let text = "cannot preserve security context without an SELinux-enabled kernel";
        return d.error(text, 1);
    }
    let mut files = parsed.operands;
    if install.directory {
        if install.strip {
            let text = "the strip option may not be used when installing a directory";
            return d.error(text, 1);
        }
        if target.is_some() {
            return d.error(
                "target directory not allowed when installing a directory",
                1,
            );
        }
    }
    if installing && replacing.backs_up() {
        if let Err(e) = replacing.backups() {
            return d.usage(e, 1);
        }
    }
    if files.is_empty() {
        return d.usage("missing file operand", 1);
    }
    if install.directory {
        // -T allows two names here, as it does for a copy.
        if let Some(extra) = files.get(2).filter(|_| literal) {
            return d.usage(format!("extra operand {}", quote(Path::new(extra))), 1);
        }
    }
    opts.overwrite = replacing.overwrite();
    opts.update = replacing.older();
    if !moving && replacing.backs_up() {
        let keeps = matches!(opts.overwrite, Overwrite::NoClobber | Overwrite::Refuse);
        if keeps {
            let text = "--backup is mutually exclusive with -n or --update=none-fail";
            return d.usage(text, 1);
        }
        opts.backup = match replacing.backups() {
            Ok(b) => b,
            Err(e) => return d.usage(e, 1),
        };
    }
    if install.directory {
        if let Err(status) = install.settle(&asked, &mut opts, &d) {
            return status;
        }
        let mut status = ExitCode::SUCCESS;
        for f in files {
            end_without_reader();
            if let Err((f, e)) = install.mkdir(Path::new(f), verbose) {
                let refused = step(&e);
                let what = match refused {
                    Some(Step::Ownership(_)) if NAMES_OWNERSHIP => {
                        "change owner and permissions of"
                    }
                    Some(Step::Mode(_)) => "change permissions of",
                    _ => "create directory",
                };
                let reason = file_error(refused.map_or(&e, Step::reason));
                status = d.error(
                    format!("cannot {what} {}: {reason}", bu_quote::locale(f)),
                    1,
                )
            }
        }
        return status;
    }
    // A hard link is one to what a symbolic link leads to, also within a tree.
    opts.follow = follow.unwrap_or(if opts.recursive && opts.operation != Operation::HardLink {
        Follow::Physical
    } else {
        Follow::Logical
    });
    if target.is_some() && literal {
        return d.error(
            "cannot combine --target-directory (-t) and --no-target-directory (-T)",
            1,
        );
    }
    let way: PathBuf;
    let mut dest = target.unwrap_or_else(|| Path::new(files.pop().unwrap()));
    if files.is_empty() {
        return d.usage(
            format!("missing destination file operand after {}", quote(dest)),
            1,
        );
    }
    let settles = target.is_some() && install.leading;
    if settles {
        if let Err(status) = install.settle(&asked, &mut opts, &d) {
            return status;
        }
        match install.mkdir(dest, verbose) {
            // What is in the way is reported below, as it is without -D.
            Err((_, e)) if e.kind() == io::ErrorKind::NotADirectory => {}
            Err((at, e)) => {
                let reason = file_error(&e);
                return d.error(
                    format!("cannot create directory {}: {reason}", quote(at)),
                    1,
                );
            }
            Ok(()) => {}
        }
    }
    // On a Mac, `mv Notes notes` gives a directory the other name, and does not move it into itself.
    let respelled = || match files[..] {
        [only] if moving && target.is_none() => fs::symlink_metadata(only)
            .is_ok_and(|m| !m.is_file() && bu_copy::respelled(Path::new(only), dest)),
        _ => false,
    };
    let directory = !literal && dest.is_dir() && !respelled();
    if literal && files.len() > 1 {
        // With three names, it was taken for the destination.
        let extra = files.get(2).map_or(dest.as_os_str(), |name| name);
        return d.usage(format!("extra operand {}", quote(Path::new(extra))), 1);
    }
    if !directory && (target.is_some() || files.len() > 1) {
        let what = match target {
            Some(_) if installing => "failed to access",
            Some(_) => "target directory",
            None => "target",
        };
        let reason = match fs::metadata(dest) {
            Ok(_) => io::ErrorKind::NotADirectory.into(),
            Err(e) => e,
        };
        let reason = file_error(&reason);
        return d.error(format!("{what} {}: {reason}", quote(dest)), 1);
    }
    if moving && replacing.backs_up() {
        if opts.exchange || matches!(opts.overwrite, Overwrite::NoClobber | Overwrite::Refuse) {
            let text = "cannot combine --backup with --exchange, -n, or --update=none-fail";
            return d.usage(text, 1);
        }
        opts.backup = match replacing.backups() {
            Ok(b) => b,
            Err(e) => return d.usage(e, 1),
        };
    }
    if installing && !settles {
        if let Err(status) = install.settle(&asked, &mut opts, &d) {
            return status;
        }
    }
    if moving && strip && target.is_none() && !directory {
        let bare = trimmed(dest);
        let source = trimmed(Path::new(files[0]));
        // Without -T, a slash at either name still says that a new name is one of a directory.
        let slash = !literal && [Path::new(files[0]), dest].iter().any(|n| slashed(n));
        // Only a rename refuses it: a copy to another file system goes ahead.
        let folder = bare.parent().filter(|p| !p.as_os_str().is_empty());
        let there = folder.unwrap_or(Path::new(".")).metadata();
        let renames = source.symlink_metadata().is_ok_and(|from| {
            !from.is_dir() && there.is_ok_and(|to| to.is_dir() && to.dev() == from.dev())
        });
        if slash && renames && !opts.exchange && bare.symlink_metadata().is_err() {
            let reason = file_error(&io::ErrorKind::NotADirectory.into());
            let (from, to) = (quote(source), quote(bare));
            return d.error(format!("cannot move {from} to {to}: {reason}"), 1);
        }
        dest = bare;
    }
    if !directory && parents {
        return d.usage("with --parents, the destination must be a directory", 1);
    }
    opts.parents = parents;
    opts.named = !directory;
    opts.meets = files.len() > 1
        && (parents || opts.keep_directory_symlink || bu_copy::can_meet(&files));
    opts.warn = Some(if moving {
        |text| _ = Diagnostics("mv").error(text, 0)
    } else if installing {
        |text| _ = Diagnostics("install").error(text, 0)
    } else {
        |text| _ = Diagnostics("cp").error(text, 0)
    });
    let replaces = moving || opts.force || opts.remove_destination;
    let mut engine = Engine::new(opts);
    let mut status = ExitCode::SUCCESS;
    // Moving a link can take away the name that leads to the directory.
    if moving && directory && bu_copy::leads_through_any(dest, &files) {
        if let Ok(real) = dest.canonicalize() {
            engine.show_as(real.clone(), dest.to_owned());
            way = real;
            dest = &way
        }
    }
    if directory {
        dest = trimmed(dest)
    }
    for f in files {
        end_without_reader();
        // cp does it only for what it puts into a directory.
        let src = if strip && (moving || directory) {
            trimmed(Path::new(f))
        } else {
            Path::new(f)
        };
        let dst = if !directory {
            dest.to_owned()
        } else if parents {
            dest.join(src.strip_prefix("/").unwrap_or(src))
        } else if let Some(dots) = dots(f).filter(|_| !installing) {
            // Path::file_name normalizes away a final dot. The contents of
            // `..` go to the destination itself too.
            dest.join(if moving { dots } else { "." })
        } else {
            dest.join(src.file_name().unwrap_or(std::ffi::OsStr::new(".")))
        };
        if let Some(parent) = dst
            .parent()
            .filter(|p| !p.as_os_str().is_empty() && install.leading)
        {
            if let Err((parent, e)) = install.mkdir(parent, verbose) {
                status = d.error(
                    format!(
                        "cannot create directory {}: {}",
                        quote(parent),
                        file_error(&e)
                    ),
                    1,
                );
                continue;
            }
        }
        let mut declined = false;
        let result = engine.run(src, &dst, |there| {
            let mode = there.status.permissions().mode() & 0o7777;
            let bits = bu_sys::mode_string(mode);
            let (to, bits) = (quote(there.name), &bits[1..]);
            match there.protected {
                true if replaces => {
                    bu_sys::eprint!("{name}: replace {to}, overriding mode {mode:04o} ({bits})? ")
                }
                true => bu_sys::eprint!(
                    "{name}: unwritable {to} (mode {mode:04o}, {bits}); try anyway? "
                ),
                false => bu_sys::eprint!("{name}: overwrite {to}? "),
            }
            io::stderr().flush()?;
            let mut answer = Vec::new();
            io::stdin().lock().read_until(b'\n', &mut answer)?;
            let yes = bu_answer::is_yes(&answer);
            declined |= !yes;
            Ok(yes)
        });
        match result {
            Ok(_) if declined => status = ExitCode::FAILURE,
            Ok(bu_copy::Outcome::Repeated { directory }) => {
                let kind = if directory { "directory" } else { "file" };
                let name = quote(src);
                d.error(
                    format!("warning: source {kind} {name} specified more than once"),
                    0,
                );
            }
            Ok(_) => (),
            Err(e) => {
                let reason = file_error(ownership(&e).unwrap_or(&e));
                let msg = match reason.as_str() {
                    _ if NAMES_OWNERSHIP && ownership(&e).is_some() => {
                        format!(
                            "cannot change ownership of {}: {reason}",
                            engine.shown(&dst)
                        )
                    }
                    _ if bu_copy::message(&e).is_some() => reason,
                    _ if e.kind() == io::ErrorKind::IsADirectory
                        && e.get_ref().is_none()
                        && src.is_dir() =>
                    {
                        let prefix = if installing { "" } else { "-r not specified; " };
                        format!("{prefix}omitting directory {}", quote(src))
                    }
                    // rename(2) says so about a directory and a name below it.
                    _ if moving && e.kind() == io::ErrorKind::InvalidInput && src.is_dir() => {
                        format!(
                            "cannot move {} to a subdirectory of itself, {}",
                            quote(src),
                            engine.shown(&dst)
                        )
                    }
                    _ if e.raw_os_error().is_some() || ownership(&e).is_some() => format!(
                        "cannot {} {} to {}: {reason}",
                        if moving { "move" } else { "copy" },
                        quote(src),
                        engine.shown(&dst)
                    ),
                    _ => reason,
                };
                for line in msg.lines() {
                    status = d.error(line, 1)
                }
            }
        }
    }
    status
}
