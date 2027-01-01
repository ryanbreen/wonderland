#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};
const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("all-targets", Some('A'), Arg::Flag),
    Spec::new("lazy", Some('l'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("recursive", Some('R'), Arg::Flag),
    Spec::new("types", Some('t'), Arg::Required),
    Spec::new("test-opts", Some('O'), Arg::Required),
    Spec::new("detach-loop", Some('d'), Arg::Flag),
    Spec::new("read-only", Some('r'), Arg::Flag),
    Spec::new("namespace", Some('N'), Arg::Required),
    Spec::new("internal-only", Some('i'), Arg::Flag),
    Spec::new("no-mtab", Some('n'), Arg::Flag),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("no-canonicalize", Some('c'), Arg::Flag),
    Spec::new("fake", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: umount [OPTIONS] TARGET... | -a [-t TYPES] [-O OPTIONS]
  -l, --lazy        Detach now and release held resources later
  -f, --force       Ask the kernel to force removal
  -R, --recursive   Remove children before their parent
  -A, --all-targets  Remove every mount of the device mounted on TARGET
  -a, --all         Process the mount table in reverse
  -t, --types LIST  Filter by comma-separated types, with no for exclusions
  -O, --test-opts LIST  With -a, only mounts that have these options
  -r, --read-only   Make a mount that is busy read-only instead
  -d, --detach-loop  Free the loop device of the mount as well
  -N, --namespace NS  Work in the mount namespace of a process ID or a file
  -i, --internal-only  Do not run /sbin/umount.TYPE
  -n, --no-mtab     Write no /etc/mtab, as in any case
  -q, --quiet       Omit missing mount diagnostics
  -v, --verbose     Report successful detachments
  -c, --no-canonicalize  Use literal target paths
      --fake        Resolve targets without detaching
  -h, --help        Show this guide
  -V, --version     Show the version
";
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("umount");
    // What /etc/fstab lets an ordinary user do is not known here, so the system decides with the
    // rights of the caller alone.
    if let Err(e) = bu_sys::rights::refuse() {
        return diag.error(e, 1);
    }
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = bu_sys::stdout();
    match run(&parsed, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

use bu_mount::{helper, Mount};
use bu_sys::mounting::{self, attribute, Context};
use std::{
    ffi::OsStr,
    fs::File,
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    path::{Path, PathBuf},
};

/// What this asks of the kernel.
trait System {
    /// Whether the caller is root, who gets another answer for a path that
    /// does not exist.
    fn root(&self) -> bool;
    /// What is mounted by now.
    fn mounts(&self) -> io::Result<Vec<Mount>>;
    fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()>;
    fn read_only(&mut self, mount: &Mount) -> io::Result<()>;
    /// Have umount.TYPE do it, if there is one, and give its status.
    fn help(&mut self, mount: &Mount, given: &[&str]) -> Option<Helped>;
    /// Detach the loop device with this number, which had this name when it
    /// was mounted.
    fn free_loop(&mut self, name: &OsStr, number: Option<Number>) -> io::Result<()>;
    /// The loop device that shows a file, if there is just one.
    fn loop_of(&self, file: &Path) -> Option<OsString>;
    // These look at the path itself, which can take forever where a server is
    // gone. So nothing else here does.
    fn resolve(&self, path: &OsStr) -> io::Result<PathBuf> {
        std::fs::canonicalize(path)
    }
    fn is_directory(&self, path: &OsStr) -> bool {
        Path::new(path).is_dir()
    }
    fn is_absent(&self, path: &OsStr) -> bool {
        Path::new(path).symlink_metadata().is_err()
    }
    /// The path of a relative name, with nothing looked up.
    fn absolute(&self, path: &OsStr) -> Option<PathBuf> {
        Some(std::env::current_dir().ok()?.join(path))
    }
}

/// The major and minor number of a device.
type Number = (u64, u64);

/// The status of a helper, or its path and why it did not run.
type Helped = Result<u8, (PathBuf, io::Error)>;

/// The namespace that this came from, and the name of the one that it is in.
struct Kernel(Option<(Option<File>, OsString)>);
impl System for Kernel {
    fn root(&self) -> bool {
        bu_sys::user_ids().1 == 0
    }
    fn mounts(&self) -> io::Result<Vec<Mount>> {
        bu_mount::mounts()
    }
    fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()> {
        bu_sys::unmount(target, flags)
    }
    fn read_only(&mut self, mount: &Mount) -> io::Result<()> {
        match freeze(&mount.target) {
            Err(e) if e.raw_os_error() == Some(NO_CALL) => {}
            result => return result,
        }
        // MS_RDONLY and MS_REMOUNT, with what the mount itself has.
        let mut flags = 1 | 32;
        for option in mount.vfs.as_bytes().split(|&b| b == b',') {
            flags |= match option {
                b"nosuid" => 2,
                b"nodev" => 4,
                b"noexec" => 8,
                b"noatime" => 1 << 10,
                b"nodiratime" => 1 << 11,
                b"relatime" => 1 << 21,
                b"nosymfollow" => 1 << 8,
                _ => 0,
            };
        }
        let none = OsStr::new("");
        bu_sys::disk::attach(&mount.source, &mount.target, &mount.kind, flags, none)
    }
    fn help(&mut self, mount: &Mount, given: &[&str]) -> Option<Helped> {
        let program = helper::find("umount", &mount.kind)?;
        let mut args = vec![mount.target.clone()];
        args.extend(given.iter().map(OsString::from));
        if let Some((_, name)) = &self.0 {
            args.extend(["-N".into(), helper::namespace(name)]);
        }
        if program.subtype {
            args.extend(["-t".into(), mount.kind.clone()]);
        }
        let status = match &self.0 {
            None => program.run(&args, None),
            Some((Some(home), _)) => program.run(&args, Some(home)),
            // It must not run where a container chose what /sbin has.
            Some((None, _)) => Err(io::ErrorKind::NotFound.into()),
        };
        Some(status.map_err(|e| (program.path, e)))
    }
    fn free_loop(&mut self, name: &OsStr, number: Option<Number>) -> io::Result<()> {
        // The name may be a link that leads elsewhere by now.
        let open = |name: &Path| -> io::Result<Option<File>> {
            let device = File::open(name)?;
            let now = bu_mount::device(device.metadata()?.rdev());
            Ok(number.is_none_or(|number| number == now).then_some(device))
        };
        let device = match open(Path::new(name))? {
            Some(device) => Some(device),
            None => number.and_then(|(major, minor)| {
                let node = std::fs::canonicalize(format!("/sys/dev/block/{major}:{minor}")).ok()?;
                open(&Path::new("/dev").join(node.file_name()?)).ok()?
            }),
        };
        let moved = || io::Error::other("the name is of another device now");
        bu_sys::loopdev::detach(&device.ok_or_else(moved)?)
    }
    fn loop_of(&self, file: &Path) -> Option<OsString> {
        let mut loops = bu_loop::Loops {
            root: Path::new("/"),
            kernel: &mut bu_loop::System,
        };
        let mut found = loops.of_file(file);
        let device = found.pop().filter(|_| found.is_empty())?;
        Some(device.path.into_os_string())
    }
}

/// Make a filesystem and its mount read-only, and leave its other options as they are.
fn freeze(target: &OsStr) -> io::Result<()> {
    let filesystem = Context::of(target)?;
    filesystem.set(OsStr::new("ro"), None)?;
    filesystem.reconfigure()?;
    let mount = mounting::mounted_at(target)?;
    mounting::set_attributes(mount.as_fd(), false, attribute::READ_ONLY, 0, None)
}

/// A name for a terminal, with a question mark for each control character. Anyone may have
/// chosen those of the mounts.
fn safe(name: &[u8]) -> Vec<u8> {
    let safe = |&b: &u8| if b.is_ascii_control() { b'?' } else { b };
    name.iter().map(safe).collect()
}

fn say(pieces: &[&[u8]]) -> io::Result<()> {
    let text = safe(&pieces.concat());
    bu_sys::messages().write_all(&[b"umount: ", &text[..], b"\n"].concat())
}

/// The lowest one of the mounts that are stacked on one directory.
fn lowest(rows: &[Mount], mut row: usize) -> usize {
    for _ in 0..rows.len() {
        let on = |m: &Mount| m.id.is_some() && m.id == rows[row].parent;
        match rows.iter().position(on) {
            Some(below) if rows[below].target == rows[row].target => row = below,
            _ => break,
        }
    }
    row
}

fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let namespace = p.options.iter().rev().find(|o| o.name == "namespace");
    let mut kernel = Kernel(None);
    if let Some(namespace) = namespace.and_then(|o| o.value) {
        // A helper runs where umount came from.
        let home = File::open("/proc/self/ns/mnt").ok();
        kernel.0 = Some((home, namespace.to_owned()));
        if let Err((file, e)) = bu_mount::enter(namespace) {
            let what = b"failed to set target namespace to ";
            let error = bu_diag::file_error(&e);
            say(&[what, file.as_bytes(), b": ", error.as_bytes()])?;
            return Ok(2);
        }
    }
    dispatch(p, out, &mut kernel)
}

fn dispatch(p: &Parsed<'_>, out: &mut impl Write, system: &mut impl System) -> io::Result<u8> {
    let has = |n| p.options.iter().any(|o| o.name == n);
    let value = |n| {
        let mut options = p.options.iter().rev();
        options.find(|o| o.name == n).and_then(|o| o.value)
    };
    let flags = u32::from(has("force")) | (u32::from(has("lazy")) * 2);
    let types = value("types");
    let test = value("test-opts").map(OsStr::as_bytes);
    let (all, recursive, everywhere) = (has("all"), has("recursive"), has("all-targets"));
    for (one, other, names) in [
        (all, recursive, "--recursive --all"),
        (all, everywhere, "--all-targets --all"),
        (
            types.is_some(),
            recursive,
            "--test-opts --recursive --types",
        ),
        (has("read-only"), recursive, "--recursive --read-only"),
    ] {
        if one && other {
            let message = format!("mutually exclusive arguments: {names}");
            return Err(io::Error::other(message));
        }
    }
    if all != p.operands.is_empty() {
        let message = if all {
            "unexpected number of arguments"
        } else {
            "bad usage"
        };
        let message = format!("{message}\nTry 'umount --help' for more information.");
        return Err(io::Error::other(message));
    }
    let root = system.root();
    // Types and options select from the table alone. A target that is named goes.
    let ignored = |row: &Mount| {
        let ignored = match types {
            Some(t) => !bu_mount::matches(t, &row.kind),
            None => matches!(
                row.kind.as_bytes(),
                b"proc" | b"procfs" | b"devfs" | b"devpts" | b"sysfs" | b"rpc_pipefs" | b"nfsd"
            ),
        };
        let options = row.options.as_bytes();
        ignored || test.is_some_and(|list| !bu_mount::options_match(list, options))
    };
    // What decides that the table is read for a directory, which gives its source.
    let looked_up = [
        "force",
        "lazy",
        "read-only",
        "detach-loop",
        "no-canonicalize",
    ];
    let looked_up = looked_up.into_iter().any(has);
    // The kernel finds the mount by its path, as for every umount. So where another one
    // lies over it, that one goes. The result is what it adds to the exit status.
    let detach = |system: &mut dyn System, out: &mut dyn Write, row: &Mount| -> io::Result<u32> {
        let target = row.target.as_bytes();
        if all && ignored(row) {
            if has("verbose") {
                writeln!(
                    out,
                    "{:<25}: ignored",
                    String::from_utf8_lossy(&safe(target))
                )?;
            }
            return Ok(0);
        }
        let free = has("detach-loop") && !has("fake");
        let before = if free {
            system.mounts().unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut read_only = false;
        let mut helped = None;
        if !has("fake") && !has("internal-only") && !row.kind.is_empty() {
            out.flush()?;
            // The table is none of a helper's business for one mount of several.
            let bare = has("no-mtab") || recursive;
            let given = [
                (bare, "-n"),
                (has("lazy"), "-l"),
                (has("force"), "-f"),
                (has("verbose"), "-v"),
                (has("read-only"), "-r"),
            ];
            let given = given
                .iter()
                .filter(|(given, _)| *given)
                .map(|(_, name)| *name);
            helped = system.help(row, &given.collect::<Vec<_>>());
        }
        match &helped {
            None | Some(Ok(0)) => {}
            Some(Ok(status)) => return Ok(u32::from(*status)),
            Some(Err((path, _))) => {
                let path = path.as_os_str().as_bytes();
                say(&[target, b": failed to execute ", path, b"."])?;
                return Ok(126);
            }
        }
        if !has("fake") && helped.is_none() {
            if let Err(e) = system.unmount(&row.target, flags) {
                // What is not in the table would lose options such as nosuid.
                let known = !row.kind.is_empty();
                let busy = e.kind() == io::ErrorKind::ResourceBusy && has("read-only") && known;
                read_only = busy && system.read_only(row).is_ok();
                if !read_only {
                    let error = match e.kind() {
                        io::ErrorKind::ResourceBusy => "target is busy".into(),
                        io::ErrorKind::NotFound => "no mount point specified".into(),
                        // Nothing is mounted where the path leads.
                        io::ErrorKind::InvalidInput if has("quiet") => return Ok(FAILED),
                        io::ErrorKind::InvalidInput => "not mounted".into(),
                        io::ErrorKind::PermissionDenied if !system.root() => {
                            "must be superuser to unmount".into()
                        }
                        _ => bu_diag::file_error(&e),
                    };
                    say(&[target, b": ", error.as_bytes(), b"."])?;
                    return Ok(FAILED);
                }
            }
        }
        if has("verbose") {
            let what = if read_only {
                "busy, and read-only now"
            } else if all {
                "successfully unmounted"
            } else {
                "unmounted"
            };
            if all {
                writeln!(
                    out,
                    "{:<25}: {what}",
                    String::from_utf8_lossy(&safe(target))
                )?;
            } else if (recursive || everywhere) && !looked_up || row.source.is_empty() {
                say(&[target, b" ", what.as_bytes()])?;
            } else {
                let source = row.source.as_bytes();
                say(&[target, b" (", source, b") ", what.as_bytes()])?;
            }
        }
        if !free || read_only {
            return Ok(0);
        }
        // The device of the mount that went, which may have covered the one asked for.
        let after = system.mounts();
        let stays = |m: &Mount| match &after {
            Ok(after) => after.iter().any(|n| n.id == m.id && n.target == m.target),
            Err(_) => m.id != row.id,
        };
        let mut gone = before.iter().rev().filter(|m| !stays(m));
        let went = if row.kind.is_empty() {
            // The path is not the table's, so tell by what the table lost. A
            // mount that is shared goes in several places.
            let went = gone.next();
            went.filter(|first| gone.all(|m| m.device.is_some() && m.device == first.device))
        } else {
            gone.find(|m| m.target == row.target)
        };
        let Some(went) = went else {
            if row.kind.is_empty() {
                say(&[
                    target,
                    b": unmounted, but its loop device is not known, and stays.",
                ])?;
                return Ok(FAILED);
            }
            return Ok(0);
        };
        let source = &went.source;
        let number = source.as_bytes().strip_prefix(b"/dev/loop");
        let named = number.is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit));
        // The node of a loop device can have any name.
        let numbered = went.device.is_some_and(|(major, _)| major == LOOP);
        if named || numbered && Path::new(source).is_absolute() {
            if let Err(e) = system.free_loop(source, went.device.filter(|_| numbered)) {
                // A device that frees itself with its mount is gone already.
                if e.raw_os_error() != Some(NO_DEVICE) {
                    let error = bu_diag::file_error(&e);
                    say(&[source.as_bytes(), b": cannot free: ", error.as_bytes()])?;
                    return Ok(FAILED);
                }
            }
        }
        Ok(0)
    };
    if all {
        let mut failed = false;
        for row in system.mounts()?.iter().rev() {
            failed |= detach(system, out, row)? != 0;
        }
        return Ok(if failed { FAILED as u8 } else { 0 });
    }
    // Each failure adds to the status, which stops at 255.
    let mut code = 0;
    for &arg in &p.operands {
        // A tag such as LABEL=home names a device.
        let device = bu_probe::tags::device(arg);
        let arg = device.as_deref().map_or(arg, Path::as_os_str);
        let table = system.mounts();
        let on = |path: &OsStr| {
            let mut rows = table.as_deref().unwrap_or_default().iter();
            rows.rposition(|m| Path::new(&m.target) == Path::new(path))
        };
        let literal = has("no-canonicalize");
        // The table holds real paths, so one that it has needs no look.
        let known = Path::new(arg).is_absolute() && on(arg).is_some();
        let (full, unresolved) = if literal || known {
            (None, None)
        } else {
            match system.resolve(arg) {
                Ok(full) => (Some(full), None),
                Err(e) => (None, Some(e)),
            }
        };
        // Without a look, a relative name is below the current directory.
        let place = if literal && !Path::new(arg).is_absolute() {
            system.absolute(arg)
        } else {
            None
        };
        let target = full.as_deref().map(Path::as_os_str).unwrap_or(arg);
        let place = place.as_deref().map(Path::as_os_str).unwrap_or(target);
        let directory = || !literal && system.is_directory(target);
        let named = Mount {
            target: target.to_owned(),
            ..Mount::default()
        };
        let rows = match &table {
            Ok(rows) => rows,
            // /proc may have gone with an operand before this one.
            Err(_) if !everywhere && !recursive && (literal || directory()) => {
                code += detach(system, out, &named)?;
                continue;
            }
            Err(e) => {
                let error = bu_diag::file_error(e);
                say(&[arg.as_bytes(), b": umount failed: ", error.as_bytes(), b"."])?;
                code += FAILED;
                continue;
            }
        };
        let of = |source: &OsStr| rows.iter().rposition(|m| m.source == source);
        // A directory is no source, unless the options ask for its name in the table.
        let listed = || everywhere || !recursive && !directory();
        let by_source = || of(arg).filter(|_| listed());
        // The name of an image stands for the loop device that shows it.
        let by_image = || {
            let image = full.as_deref().filter(|full| listed() && full.is_file())?;
            of(&system.loop_of(image)?)
        };
        // A look below a mount can take forever, if its server is gone.
        let below = |m: &Mount| {
            let kind = m.kind.as_bytes();
            REMOTE.iter().any(|name| kind.starts_with(name))
                && Path::new(place).starts_with(&m.target)
        };
        let covered = || has("force") && literal && rows.iter().any(below);
        let absent = || !covered() && system.is_absent(target);
        let Some(i) = on(place).or_else(by_source).or_else(by_image) else {
            if everywhere || recursive {
                if !has("quiet") {
                    let reason = if absent() { "not found" } else { "not mounted" };
                    say(&[arg.as_bytes(), b": ", reason.as_bytes()])?;
                }
                code += 1;
                continue;
            }
            if has("fake") {
                if has("verbose") {
                    say(&[arg.as_bytes(), b" unmounted"])?;
                }
                continue;
            }
            // The path as it is given can lead to a mount all the same, which
            // the kernel finds out.
            if literal {
                code += detach(system, out, &named)?;
                continue;
            }
            // A network source such as //server/share names no local file,
            // so an unresolved operand is an error only when no table row
            // carries it. The reference then stops with status 1 for a user,
            // even under --quiet, and goes on for root.
            code += FAILED;
            if let Some(e) = unresolved.filter(|_| !root) {
                say(&[arg.as_bytes(), b": ", bu_diag::file_error(&e).as_bytes()])?;
                return Ok(1);
            }
            if absent() {
                say(&[arg.as_bytes(), b": no mount point specified."])?;
            } else if !has("quiet") {
                say(&[arg.as_bytes(), b": not mounted."])?;
            }
            continue;
        };
        // Its path would detach what was mounted there later.
        if on(&rows[i].target) != Some(i) {
            say(&[arg.as_bytes(), b": umount failed: Invalid argument."])?;
            code += 1;
            continue;
        }
        if !everywhere && !recursive {
            let mut row = rows[i].clone();
            if !looked_up && Path::new(arg).is_absolute() && directory() {
                row.source.clear();
            }
            code += detach(system, out, &row)?;
            continue;
        }
        // With --all-targets the mounts of the same device come from the last
        // one to the first.
        let same = |n: &usize| match (rows[*n].device, rows[i].device) {
            (Some(a), Some(b)) => a == b,
            _ => rows[*n].source == rows[i].source,
        };
        let mut left: Vec<usize> = if everywhere {
            (0..rows.len()).rev().filter(same).collect()
        } else {
            bu_mount::descendants(rows, lowest(rows, i))
        };
        if everywhere && recursive {
            let below = |&start| bu_mount::descendants(rows, start);
            left = left.iter().flat_map(below).collect();
        }
        let mut seen = vec![false; rows.len()];
        left.retain(|&n| !std::mem::replace(&mut seen[n], true));
        for (nth, &n) in left.iter().enumerate() {
            // One may have gone with another, where mounts are shared.
            let still = |m: &Mount| (m.id, &m.target) == (rows[n].id, &rows[n].target);
            if nth > 0 && system.mounts().is_ok_and(|now| !now.iter().any(still)) {
                continue;
            }
            let failed = detach(system, out, &rows[n])?;
            code += failed;
            if failed != 0 {
                break;
            }
        }
    }
    Ok(code.min(255) as u8)
}

/// What a mount that cannot be detached adds to the exit status.
const FAILED: u32 = 32;
/// The major number of loop devices.
const LOOP: u64 = 7;
/// How the types of file systems start whose files can wait for a server.
const REMOTE: [&[u8]; 9] = [
    b"nfs",
    b"cifs",
    b"smb",
    b"9p",
    b"afs",
    b"ceph",
    b"fuse",
    b"autofs",
    b"virtiofs",
];
/// ENXIO, which a loop device without a file answers.
const NO_DEVICE: i32 = 6;
/// ENOSYS.
const NO_CALL: i32 = 38;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A kernel with a table of its own, which finds mounts as the real one does.
    struct Fake {
        rows: Vec<Mount>,
        calls: Vec<String>,
        busy: bool,
        /// The path that the table is read below.
        proc: Option<&'static str>,
        /// How often a path was looked at.
        looks: Cell<u32>,
    }
    impl Fake {
        fn new(table: &[u8]) -> Self {
            Self {
                rows: bu_mount::parse(table, true).unwrap(),
                calls: Vec::new(),
                busy: false,
                proc: None,
                looks: Cell::new(0),
            }
        }
        /// The mount that a path leads to.
        fn visible(&self, path: &OsStr) -> Option<usize> {
            let mut at = None;
            loop {
                let id = at.map_or(Some(0), |i: usize| self.rows[i].id);
                let over = |&i: &usize| {
                    let row = &self.rows[i];
                    row.parent == id && Path::new(path).starts_with(&row.target)
                };
                let over = (0..self.rows.len()).filter(over);
                match over.min_by_key(|&i| self.rows[i].target.len()) {
                    Some(next) => at = Some(next),
                    None => return at.filter(|&i| self.rows[i].target == path),
                }
            }
        }
        fn run(&mut self, args: &[&str]) -> u8 {
            let args: Vec<OsString> = args.iter().map(Into::into).collect();
            let p = bu_opt::getopt_native(OPTIONS, &args).unwrap();
            dispatch(&p, &mut io::sink(), self).unwrap()
        }
    }
    impl System for Fake {
        fn root(&self) -> bool {
            false
        }
        fn mounts(&self) -> io::Result<Vec<Mount>> {
            if self
                .proc
                .is_some_and(|p| self.visible(p.as_ref()).is_none())
            {
                return Err(io::ErrorKind::NotFound.into());
            }
            Ok(self.rows.clone())
        }
        fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()> {
            self.calls.push(format!("{} {flags}", target.display()));
            let link = target == "/link";
            let Some(i) = self.visible(if link { "/l".as_ref() } else { target }) else {
                return Err(io::ErrorKind::InvalidInput.into());
            };
            let used = self.rows.iter().any(|m| m.parent == self.rows[i].id);
            if self.busy || used && flags & 2 == 0 {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            self.rows.remove(i);
            Ok(())
        }
        fn read_only(&mut self, mount: &Mount) -> io::Result<()> {
            self.calls.push(format!("ro {}", mount.target.display()));
            Ok(())
        }
        fn help(&mut self, mount: &Mount, given: &[&str]) -> Option<Helped> {
            let status = mount.kind.to_str()?.strip_prefix("helped")?.parse().ok()?;
            let given = given.join(" ");
            self.calls
                .push(format!("help {} {given}", mount.target.display()));
            Some(Ok(status))
        }
        fn free_loop(&mut self, name: &OsStr, number: Option<Number>) -> io::Result<()> {
            let (_, minor) = number.unwrap();
            self.calls.push(format!("free {} {minor}", name.display()));
            Ok(())
        }
        fn absolute(&self, path: &OsStr) -> Option<PathBuf> {
            Some(Path::new("/a").join(path))
        }
        fn loop_of(&self, file: &Path) -> Option<OsString> {
            let image = file.ends_with("Cargo.toml");
            image.then(|| "/dev/loop3".into())
        }
        fn resolve(&self, path: &OsStr) -> io::Result<PathBuf> {
            self.looks.set(self.looks.get() + 1);
            std::fs::canonicalize(path)
        }
        fn is_directory(&self, path: &OsStr) -> bool {
            self.looks.set(self.looks.get() + 1);
            Path::new(path).is_dir()
        }
        fn is_absent(&self, path: &OsStr) -> bool {
            self.looks.set(self.looks.get() + 1);
            Path::new(path).symlink_metadata().is_err()
        }
    }

    const TABLE: &[u8] = b"1 0 0:1 / /a rw - ufs x rw\n2 1 0:2 / /a/b rw,noexec - ufs y rw\n\
        3 0 0:3 / /ab rw - proc z rw\n4 0 7:3 / /l rw - ext4 /dev/loop3 rw\n\
        5 0 0:1 / /c rw - ufs x rw\n6 0 0:9 / /mnt/share rw - smbfs //server/share rw\n";

    fn calls(args: &[&str], busy: bool) -> (u8, Vec<String>) {
        let mut fake = Fake::new(TABLE);
        fake.busy = busy;
        (fake.run(args), fake.calls)
    }

    #[test]
    fn only_the_mounts_asked_for_detach() {
        for (args, expected) in [
            (&["-alf", "-t", "ufs"][..], &["/c 3", "/a/b 3", "/a 3"][..]),
            (
                &["-al", "-O", "nonoexec"],
                &["/mnt/share 2", "/c 2", "/l 2", "/a 2"],
            ),
            (&["-a", "-O", "+noexec"], &["/a/b 0"]),
            (&["-Rc", "-l", "/a"], &["/a/b 2", "/a 2"]),
            (&["-Alc", "/a"], &["/c 2", "/a 2"]),
            (&["-ARc", "/a"], &["/c 0", "/a/b 0", "/a 0"]),
            (&["-dc", "/l"], &["/l 0", "free /dev/loop3 3"]),
            (&["-dc", "/link"], &["/link 0", "free /dev/loop3 3"]),
            (&["-dc", "/c"], &["/c 0"]),
            (&["--fake", "-dc", "/l"], &[]),
            // This source names no local file.
            (&["//server/share"], &["/mnt/share 0"]),
        ] {
            let (status, calls) = calls(args, false);
            assert_eq!(
                (status, &calls[..]),
                (
                    0,
                    &expected.iter().map(ToString::to_string).collect::<Vec<_>>()[..]
                ),
                "{args:?}"
            );
        }
    }

    /// A look at a mount whose server is gone does not come back.
    #[test]
    fn a_dead_mount_goes_without_a_look_at_it() {
        for (args, status, expected) in [
            (&["-f", "/c"][..], 0, &["/c 1"][..]),
            (&["-l", "/c"], 0, &["/c 2"]),
            (&["-fc", "/c/"], 0, &["/c 1"]),
            (&["-dc", "/./l"], 0, &["/l 0", "free /dev/loop3 3"]),
            // The kernel knows where a path leads that the table does not have.
            (&["-fc", "link", "/none"], 32 + 32, &["link 1", "/none 1"]),
            (&["-qc", "/none"], 32, &["/none 0"]),
            // A relative name is one of the table's too.
            (&["-Rfc", "b"], 0, &["/a/b 1"]),
            (&["-Rfc", "./b/"], 0, &["/a/b 1"]),
            (&["-Rfc", "/mnt/share/none"], 1, &[]),
        ] {
            let mut fake = Fake::new(TABLE);
            let found = fake.run(args);
            let expected: Vec<_> = expected.iter().map(ToString::to_string).collect();
            assert_eq!((found, &fake.calls), (status, &expected), "{args:?}");
            assert_eq!(fake.looks.get(), 0, "{args:?}");
        }
    }

    #[test]
    fn stacked_mounts_go_as_the_reference_takes_them() {
        // L is hidden by S over the directory above it, and N is at the same path again.
        const AGAIN: &str = "1 0 0:1 / / rw - x top rw\n2 1 0:2 / /srv/log rw - x L rw\n\
            3 1 0:3 / /srv rw - x S rw\n4 3 0:4 / /srv/log rw - x N rw\n";
        // A is at /a and at /b, where B lies over it with K inside.
        const BOUND: &str = "1 0 0:1 / / rw - x top rw\n2 1 0:2 / /a rw - x A rw\n\
            3 1 0:2 / /b rw - x A rw\n4 3 0:3 / /b rw - x B rw\n5 4 0:4 / /b/k rw - x K rw\n";
        const STACK: &str = "1 0 0:1 / / rw - x top rw\n2 1 0:2 / /a rw - x one rw\n\
            3 2 0:3 / /a rw - x two rw\n4 3 0:4 / /a rw - x three rw\n\
            5 1 0:5 / /c rw - x /a rw\n";
        // What is left is what Debian 13's umount leaves of the same mounts.
        for (table, args, status, left) in [
            (AGAIN, &["-c", "/srv/log"][..], 0, "top L S"),
            (AGAIN, &["-c", "/srv/log", "/srv/log"], 32, "top L S"),
            (AGAIN, &["-c", "N"], 0, "top L S"),
            (AGAIN, &["-c", "L", "N"], 1, "top L S"),
            (AGAIN, &["-Rc", "/srv"], 0, "top L"),
            (AGAIN, &["-Ac", "/srv/log"], 0, "top L S"),
            (BOUND, &["-Ac", "/a"], 32, "top A A B K"),
            (BOUND, &["-c", "/b/k", "/b"], 0, "top A A"),
            (BOUND, &["-ARc", "/a"], 0, "top"),
            (BOUND, &["-ARc", "K", "A"], 1, "top A A B"),
            (BOUND, &["-ARc", "/b"], 0, "top A A"),
            (BOUND, &["-Rc", "/b"], 0, "top A"),
            (STACK, &["-c", "/a", "/a"], 0, "top one /a"),
            (STACK, &["-c", "/a", "/a", "/a", "/a"], 0, "top"),
            (STACK, &["-c", "one"], 1, "top one two three /a"),
            (STACK, &["-Ac", "one", "/c"], 1, "top one two three"),
            (STACK, &["-ARc", "/a"], 0, "top one two /a"),
            (STACK, &["-Rc", "/a"], 0, "top /a"),
        ] {
            let mut fake = Fake::new(table.as_bytes());
            let found = fake.run(args);
            let rows: Vec<_> = fake
                .rows
                .iter()
                .map(|m| m.source.to_str().unwrap())
                .collect();
            assert_eq!((found, rows.join(" ").as_str()), (status, left), "{args:?}");
        }
    }

    #[test]
    fn the_loop_device_of_the_mount_that_went_is_freed() {
        const TABLE: &str = "1 0 0:1 / / rw - x top rw\n2 1 7:1 / /a ro - ext4 /dev/loop1 ro\n\
            3 2 7:2 / /a rw - ext4 /dev/loop2 rw\n";
        for (args, expected) in [
            (&["-ad", "-O", "ro"][..], "/a 0, free /dev/loop2 2"),
            (
                &["-ad", "-t", "ext4"],
                "/a 0, free /dev/loop2 2, /a 0, free /dev/loop1 1",
            ),
            (&["-dc", "/a"], "/a 0, free /dev/loop2 2"),
        ] {
            let mut fake = Fake::new(TABLE.as_bytes());
            assert_eq!(fake.run(args), 0, "{args:?}");
            assert_eq!(fake.calls.join(", "), expected, "{args:?}");
        }
    }

    #[test]
    fn directories_go_by_path_once_the_table_has_gone() {
        const TABLE: &str = "1 0 0:1 / / rw - x top rw\n2 1 0:2 / /usr rw - proc proc rw\n\
            3 1 0:3 / /dev rw - sysfs sysfs rw\n";
        for (args, status, left) in [
            (&["-l", "/usr", "/dev"][..], 0, 1),
            (&["-A", "/usr", "/dev"], 32, 2),
        ] {
            let mut fake = Fake::new(TABLE.as_bytes());
            fake.proc = Some("/usr");
            let found = fake.run(args);
            assert_eq!((found, fake.rows.len()), (status, left), "{args:?}");
        }
    }

    #[test]
    fn a_helper_takes_the_place_of_the_kernel() {
        const TABLE: &str = "1 0 0:1 / / rw - x top rw\n2 1 0:2 / /a rw - helped0 a rw\n\
            3 1 0:3 / /b rw - helped3 b rw\n";
        for (args, status, expected) in [
            (
                &["-c", "/a", "/b", "/b"][..],
                6,
                "help /a , help /b , help /b ",
            ),
            (&["-rfc", "-lnv", "/a"], 0, "help /a -n -l -f -v -r"),
            (&["-Rc", "/b"], 3, "help /b -n"),
            (&["-ic", "/b"], 0, "/b 0"),
            (&["-a", "-t", "helped3"], 32, "help /b "),
            (&["--fake", "-c", "/b"], 0, ""),
        ] {
            let mut fake = Fake::new(TABLE.as_bytes());
            assert_eq!(fake.run(args), status, "{args:?}");
            assert_eq!(fake.calls.join(", "), expected, "{args:?}");
        }
    }

    #[test]
    fn a_busy_mount_becomes_read_only_on_request() {
        assert_eq!(calls(&["-c", "/c"], true), (32, vec!["/c 0".into()]));
        let expected = vec!["/c 0".into(), "ro /c".into()];
        assert_eq!(calls(&["-rdc", "/c"], true), (0, expected));
    }

    #[test]
    fn help_lists_every_option() {
        assert_eq!(bu_opt::unlisted(OPTIONS, HELP), Vec::<String>::new());
    }
}
