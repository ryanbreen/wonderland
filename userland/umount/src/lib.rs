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
  -i, --internal-only  Run no helper, as in any case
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
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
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
    let mut out = io::stdout().lock();
    match run(&parsed, &mut out).and_then(|code| {
        out.flush()?;
        Ok(code)
    }) {
        Ok(code) => ExitCode::from(code),
        Err(e) => diag.error(e, 1),
    }
}

use bu_mount::Mount;
use std::{collections::HashMap, ffi::OsStr, fs::File, os::unix::ffi::OsStrExt, path::Path};

/// What this asks of the kernel.
trait System {
    /// Whether the caller is root, who gets another answer for a path that
    /// does not exist.
    fn root(&self) -> bool;
    fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()>;
    fn read_only(&mut self, mount: &Mount) -> io::Result<()>;
    fn free_loop(&mut self, device: &OsStr) -> io::Result<()>;
}

struct Kernel;
impl System for Kernel {
    fn root(&self) -> bool {
        bu_sys::user_ids().1 == 0
    }
    fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()> {
        bu_sys::unmount(target, flags)
    }
    fn read_only(&mut self, mount: &Mount) -> io::Result<()> {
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
    fn free_loop(&mut self, device: &OsStr) -> io::Result<()> {
        bu_sys::loopdev::detach(&File::open(device)?)
    }
}

fn say(pieces: &[&[u8]]) -> io::Result<()> {
    io::stderr().write_all(&[b"umount: ", &pieces.concat()[..], b"\n"].concat())
}

/// The mounts of the table, and which of them are gone by now.
struct Mounts<'a> {
    rows: &'a [Mount],
    parents: Vec<Option<usize>>,
    gone: Vec<bool>,
}
impl<'a> Mounts<'a> {
    fn new(rows: &'a [Mount]) -> Self {
        let ids: HashMap<_, _> = (0..rows.len())
            .filter_map(|i| Some((rows[i].id?, i)))
            .collect();
        let parent = |row: &Mount| ids.get(&row.parent?).copied();
        Self {
            rows,
            parents: rows.iter().map(parent).collect(),
            gone: vec![false; rows.len()],
        }
    }
    /// Whether the path of a mount leads to another one, which is mounted over it or
    /// over a directory above it. umount(2) would detach that one instead.
    fn covered(&self, row: usize) -> bool {
        // From the mount up to the root of the tree.
        let mut line = vec![row];
        while let Some(above) = self.parents[line[line.len() - 1]] {
            if line.contains(&above) {
                break;
            }
            line.push(above);
        }
        let target = Path::new(&self.rows[row].target);
        (0..self.rows.len()).any(|other| {
            let over = match self.rows[other].id {
                Some(_) => self.parents[other].is_some_and(|on| line.contains(&on)),
                // Without IDs the table's order says which one came later.
                None => other > row,
            };
            over && !self.gone[other]
                && !line.contains(&other)
                && target.starts_with(&self.rows[other].target)
        })
    }
    /// The lowest one of the mounts that are stacked on one directory.
    fn lowest(&self, mut row: usize) -> usize {
        for _ in 0..self.rows.len() {
            let below = self.parents[row].filter(|&i| i != row);
            match below.filter(|&i| self.rows[i].target == self.rows[row].target) {
                Some(below) => row = below,
                None => break,
            }
        }
        row
    }
}

fn run(p: &Parsed<'_>, out: &mut impl Write) -> io::Result<u8> {
    let namespace = p.options.iter().rev().find(|o| o.name == "namespace");
    if let Some(namespace) = namespace.and_then(|o| o.value) {
        if let Err((file, e)) = bu_mount::enter(namespace) {
            let what = b"failed to set target namespace to ";
            let error = bu_diag::file_error(&e);
            say(&[what, file.as_bytes(), b": ", error.as_bytes()])?;
            return Ok(2);
        }
    }
    dispatch(p, out, &bu_mount::mounts()?, &mut Kernel)
}

fn dispatch(
    p: &Parsed<'_>,
    out: &mut impl Write,
    rows: &[Mount],
    system: &mut impl System,
) -> io::Result<u8> {
    let has = |n| p.options.iter().any(|o| o.name == n);
    let value = |n| {
        let mut options = p.options.iter().rev();
        options.find(|o| o.name == n).and_then(|o| o.value)
    };
    let flags = u32::from(has("force")) | (u32::from(has("lazy")) * 2);
    let types = value("types");
    let test = value("test-opts").map(OsStr::as_bytes);
    let (all, recursive, everywhere) = (has("all"), has("recursive"), has("all-targets"));
    if all && (recursive || everywhere) {
        let other = if recursive {
            "recursive"
        } else {
            "all-targets"
        };
        let message = format!("mutually exclusive arguments: --{other} --all");
        return Err(io::Error::other(message));
    }
    if all != p.operands.is_empty() {
        return Err(io::Error::other("specify targets or --all"));
    }
    let root = system.root();
    let mut ok = false;
    let mut failed = false;
    let mut mounts = Mounts::new(rows);
    let ignored = |i: usize| {
        let row = &rows[i];
        let ignored = match types {
            Some(t) => !bu_mount::matches(t, &row.kind),
            None => {
                all && matches!(
                    row.kind.as_bytes(),
                    b"proc" | b"procfs" | b"devfs" | b"devpts" | b"sysfs" | b"rpc_pipefs" | b"nfsd"
                )
            }
        };
        let options = row.options.as_bytes();
        ignored || all && test.is_some_and(|list| !bu_mount::options_match(list, options))
    };
    let mut done = vec![false; rows.len()];
    let mut detach = |mounts: &mut Mounts, i: usize| -> io::Result<bool> {
        let row = &rows[i];
        if done[i] {
            return Ok(true);
        }
        let target = row.target.as_bytes();
        if ignored(i) {
            if all && has("verbose") {
                writeln!(out, "{:<25}: ignored", row.target.display())?;
            }
            return Ok(true);
        }
        if mounts.covered(i) {
            say(&[target, b": covered by another mount."])?;
            return Ok(false);
        }
        let mut read_only = false;
        if !has("fake") {
            if let Err(e) = system.unmount(&row.target, flags) {
                let busy = e.kind() == io::ErrorKind::ResourceBusy && has("read-only");
                read_only = busy && system.read_only(row).is_ok();
                if !read_only {
                    let error = match e.kind() {
                        io::ErrorKind::ResourceBusy => "target is busy".into(),
                        _ => bu_diag::file_error(&e),
                    };
                    say(&[target, b": ", error.as_bytes(), b"."])?;
                    return Ok(false);
                }
            }
        }
        done[i] = true;
        mounts.gone[i] = !read_only;
        ok = true;
        if has("verbose") {
            let what = if read_only {
                "busy, and read-only now"
            } else if all {
                "successfully unmounted"
            } else {
                "unmounted"
            };
            let name = row.target.display();
            if all {
                writeln!(out, "{name:<25}: {what}")?;
            } else if recursive || everywhere {
                writeln!(out, "umount: {name} {what}")?;
            } else {
                writeln!(out, "umount: {name} ({}) {what}", row.source.display())?;
            }
        }
        let looped = row.source.as_bytes().strip_prefix(b"/dev/loop");
        let looped = looped.is_some_and(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit));
        if has("detach-loop") && looped && !read_only && !has("fake") {
            if let Err(e) = system.free_loop(&row.source) {
                // A device that frees itself with its mount is gone already.
                if e.raw_os_error() != Some(NO_DEVICE) {
                    let error = bu_diag::file_error(&e);
                    say(&[row.source.as_bytes(), b": cannot free: ", error.as_bytes()])?;
                    return Ok(false);
                }
            }
        }
        Ok(true)
    };
    // The next one that nothing covers, or that is left alone anyway. Those that stay
    // covered come last, to be reported.
    let next = |mounts: &Mounts, left: &mut Vec<usize>| {
        let free = |&i: &usize| mounts.gone[i] || ignored(i) || !mounts.covered(i);
        (!left.is_empty()).then(|| left.remove(left.iter().position(free).unwrap_or(0)))
    };
    if all {
        let mut left = (0..rows.len()).rev().collect();
        while let Some(i) = next(&mounts, &mut left) {
            failed |= !detach(&mut mounts, i)?
        }
    }
    for &arg in &p.operands {
        let (full, unresolved) = if has("no-canonicalize") {
            (None, None)
        } else {
            match std::fs::canonicalize(arg) {
                Ok(full) => (Some(full), None),
                Err(e) => (None, Some(e)),
            }
        };
        let target = full.as_deref().map(Path::as_os_str).unwrap_or(arg);
        let named = |m: &Mount| m.target == target || !recursive && m.source == arg;
        let found = (0..rows.len())
            .rev()
            .find(|&i| named(&rows[i]) && !mounts.gone[i] && !mounts.covered(i));
        let Some(i) = found.or_else(|| rows.iter().rposition(named)) else {
            // A network source such as //server/share names no local file,
            // so an unresolved operand is an error only when no table row
            // carries it. The reference then stops with status 1 for a user,
            // even under --quiet, and goes on for root.
            if let Some(e) = unresolved {
                if root {
                    say(&[arg.as_bytes(), b": no mount point specified."])?;
                    failed = true;
                    continue;
                }
                say(&[arg.as_bytes(), b": ", bu_diag::file_error(&e).as_bytes()])?;
                return Ok(1);
            }
            if !has("quiet") {
                missing(arg)?
            }
            failed = true;
            continue;
        };
        // With --all-targets the mounts of the same device come from the last
        // one to the first.
        let same = |n: &usize| match (rows[*n].device, rows[i].device) {
            (Some(a), Some(b)) => a == b,
            _ => rows[*n].source == rows[i].source,
        };
        let starts: Vec<usize> = if everywhere {
            (0..rows.len()).rev().filter(same).collect()
        } else {
            vec![i]
        };
        let mut left: Vec<usize> = if recursive {
            let below = |&start| bu_mount::descendants(rows, mounts.lowest(start));
            starts.iter().flat_map(below).collect()
        } else {
            starts
        };
        while let Some(index) = next(&mounts, &mut left) {
            if !detach(&mut mounts, index)? {
                failed = true;
                break;
            }
        }
    }
    Ok(if !failed {
        0
    } else if ok {
        64
    } else {
        32
    })
}

/// ENXIO, which a loop device without a file answers.
const NO_DEVICE: i32 = 6;

fn missing(path: &OsStr) -> io::Result<()> {
    io::stderr().write_all(&[b"umount: " as &[u8], path.as_bytes(), b": not mounted.\n"].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        calls: Vec<String>,
        busy: bool,
    }
    impl System for Fake {
        fn root(&self) -> bool {
            false
        }
        fn unmount(&mut self, target: &OsStr, flags: u32) -> io::Result<()> {
            self.calls.push(format!("{} {flags}", target.display()));
            if self.busy {
                return Err(io::ErrorKind::ResourceBusy.into());
            }
            Ok(())
        }
        fn read_only(&mut self, mount: &Mount) -> io::Result<()> {
            self.calls.push(format!("ro {}", mount.target.display()));
            Ok(())
        }
        fn free_loop(&mut self, device: &OsStr) -> io::Result<()> {
            self.calls.push(format!("free {}", device.display()));
            Ok(())
        }
    }

    const TABLE: &[u8] = b"1 0 0:1 / /a rw - ufs x rw\n2 1 0:2 / /a/b rw,noexec - ufs y rw\n\
        3 0 0:3 / /ab rw - proc z rw\n4 0 7:3 / /l rw - ext4 /dev/loop3 rw\n\
        5 0 0:1 / /c rw - ufs x rw\n6 0 0:9 / /mnt/share rw - smbfs //server/share rw\n";

    fn calls(args: &[&str], busy: bool) -> (u8, Vec<String>) {
        calls_in(TABLE, args, busy)
    }

    fn calls_in(table: &[u8], args: &[&str], busy: bool) -> (u8, Vec<String>) {
        let rows = bu_mount::parse(table, true).unwrap();
        let args: Vec<OsString> = args.iter().map(Into::into).collect();
        let p = bu_opt::getopt_native(OPTIONS, &args).unwrap();
        let mut fake = Fake {
            busy,
            ..Fake::default()
        };
        let status = dispatch(&p, &mut io::sink(), &rows, &mut fake).unwrap();
        (status, fake.calls)
    }

    #[test]
    fn only_the_mounts_asked_for_detach() {
        for (args, expected) in [
            (&["-alf", "-t", "ufs"][..], &["/c 3", "/a/b 3", "/a 3"][..]),
            (
                &["-a", "-O", "nonoexec"],
                &["/mnt/share 0", "/c 0", "/l 0", "/a 0"],
            ),
            (&["-a", "-O", "+noexec"], &["/a/b 0"]),
            (&["-Rc", "-l", "/a"], &["/a/b 2", "/a 2"]),
            (&["-Ac", "/a"], &["/c 0", "/a 0"]),
            (&["-ARc", "/a"], &["/c 0", "/a/b 0", "/a 0"]),
            (&["-dc", "/l"], &["/l 0", "free /dev/loop3"]),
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

    #[test]
    fn a_mount_that_covers_another_stays() {
        // B lies over the second mount of A, and D over the directory of the third.
        let table = b"1 0 0:1 / / rw - x root rw\n2 1 0:2 / /a rw - x A rw\n\
            3 1 0:2 / /b ro - x A rw\n4 3 0:3 / /b rw - x B rw\n5 1 0:4 / /c rw - x C rw\n\
            6 5 0:2 / /c/d ro - x A rw\n7 5 0:5 / /c rw - x D rw\n";
        for (args, status, expected) in [
            (&["-Ac", "/a"][..], 64, &["/a"][..]),
            (&["-a", "-O", "ro"], 32, &[]),
            (&["-c", "/c/d"], 32, &[]),
            (&["-c", "/b"], 0, &["/b"]),
            (&["-c", "/b", "/b"], 0, &["/b", "/b"]),
            (&["-Rc", "/b"], 0, &["/b", "/b"]),
            (&["-Rc", "/c"], 0, &["/c", "/c/d", "/c"]),
            (&["-a"], 0, &["/c", "/c/d", "/c", "/b", "/b", "/a", "/"]),
        ] {
            let expected = expected.iter().map(|t| format!("{t} 0")).collect();
            assert_eq!(calls_in(table, args, false), (status, expected), "{args:?}");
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
