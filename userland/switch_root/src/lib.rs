//! switch_root(8).
#![forbid(unsafe_code)]
use bu_opt::{Arg::*, Spec};
use std::ffi::OsStr;
use std::{ffi::OsString, process::ExitCode};
const NAME: &str = "switch_root";
fn fail(msg: impl AsRef<std::ffi::OsStr>) -> ! {
    bu_run::fail(NAME, msg, 1)
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = bu_opt::parse_native(
        &[
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
        true,
        |_| false,
    )
    .unwrap_or_else(|mut e| {
        e.push(format!("\nTry '{NAME} --help' for more information."));
        fail(e)
    });
    for o in &p.options {
        match o.name {
            "help" => {
                bu_sys::println!("Usage: switch_root NEWROOT INIT [ARG]...\nFor initial boot only.\nMove the mounted proc, dev, sys, and run trees under NEWROOT, move that mount over the old root, change root, delete what the old root holds if it is in memory (tmpfs or ramfs), and execute INIT.\nA handoff can leave mounts moved even if INIT fails.\n-h,--help\n-V,--version");
                return ExitCode::SUCCESS;
            }
            "version" => {
                return bu_diag::Diagnostics(NAME).version(env!("CARGO_PKG_VERSION"), 0);
            }
            _ => (),
        }
    }
    let [root, command @ ..] = p.operands.as_slice() else {
        usage()
    };
    if command.is_empty() {
        usage()
    }
    handoff(root, command).unwrap_or_else(|e| fail(bu_run::file_error(&e)));
    ExitCode::FAILURE
}
fn usage() -> ! {
    fail("not enough arguments\nTry 'switch_root --help' for more information.")
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn handoff(_: &OsStr, _: &[&OsStr]) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn handoff(root: &OsStr, command: &[&OsStr]) -> std::io::Result<()> {
    use std::{env, fs, path::Path};
    let root = fs::canonicalize(root)?;
    let mounts = bu_sys::mounts()?;
    let mounted = |p: &Path| mounts.iter().any(|m| m.target == p.as_os_str());
    if root == Path::new("/") || !mounted(&root) || !root.is_dir() {
        fail("new root must be a separate mount point")
    }
    let mut moves = Vec::new();
    for name in ["dev", "proc", "sys", "run"] {
        let from = Path::new("/").join(name);
        if !mounted(&from) {
            continue;
        }
        let to = root.join(name);
        if root.starts_with(&from) || !fs::symlink_metadata(&to)?.is_dir() || mounted(&to) {
            fail("unsafe mount destination")
        }
        moves.push((from, to))
    }
    let move_mount = |a: &Path, b: &Path| {
        bu_sys::disk::attach(
            a.as_os_str(),
            b.as_os_str(),
            OsStr::new(""),
            8192,
            OsStr::new(""),
        )
    };
    // Where the system does not tell all of it, the old root stays as it is.
    let old = Old::to_empty().ok().flatten();
    env::set_current_dir(&root)?;
    let mut moved = Vec::new();
    for (from, to) in moves
        .iter()
        .map(|(a, b)| (a.as_path(), b.as_path()))
        .chain([(Path::new("."), Path::new("/"))])
    {
        if let Err(e) = move_mount(from, to) {
            for (src, dst) in moved.into_iter().rev() {
                move_mount(dst, src)?
            }
            return Err(e);
        }
        moved.push((from, to));
    }
    bu_sys::process::chroot(c".")?;
    env::set_current_dir("/")?;
    if let Some(Err(e)) = old.map(|old| old.empty()) {
        bu_sys::eprintln!("{NAME}: the old root still holds files: {}", bu_run::file_error(&e));
    }
    bu_run::exec(NAME, bu_run::command(NAME, command))
}

/// The root that is left, where its files are only in memory, and nobody can reach them anymore.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
struct Old {
    root: std::fs::File,
    mount: u64,
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl Old {
    /// The root, if its contents are to go: the first process hands over, the root is a file system in memory, and
    /// that is mounted nowhere else. Another mount of it, as `mount --bind` makes, shows the same files, and the new
    /// root can be one.
    fn to_empty() -> std::io::Result<Option<Self>> {
        const TMPFS: i64 = 0x0102_1994;
        const RAMFS: i64 = 0x8584_58f6;
        use std::os::fd::AsFd;
        let root = std::fs::File::open("/")?;
        if std::process::id() != 1 || !matches!(bu_sys::fstatfs(root.as_fd())?.f_type, TMPFS | RAMFS) {
            return Ok(None);
        }
        let Some(mount) = bu_sys::mount_of(&root)? else {
            return Ok(None);
        };
        // proc_pid_mountinfo(5): a line begins with the number of the mount, and its third field is the device.
        let mounts = std::fs::read("/proc/self/mountinfo")?;
        let mounts = String::from_utf8_lossy(&mounts);
        let device = |line: &&str| line.split(' ').nth(2).map(str::to_owned);
        let own = mounts.lines().find(|line| line.split(' ').next() == Some(&mount.to_string()));
        let is_alone = own.is_some_and(|own| mounts.lines().filter(|line| device(line) == device(&own)).count() == 1);
        Ok(is_alone.then_some(Self { root, mount }))
    }
    /// Deletes everything in it, except what is mounted there. The first error is told, after the rest is gone.
    fn empty(&self) -> std::io::Result<()> {
        self.folder(&self.root)
    }
    fn folder(&self, folder: &std::fs::File) -> std::io::Result<()> {
        use bu_sys::{directory_names, Entry};
        let mut result = Ok(());
        for name in directory_names(folder)? {
            let entry = Entry { parent: Some(folder), name: name.as_ref() };
            // Names are looked up in the open folder, and no symbolic link is followed.
            let done = match entry.status() {
                Ok(status) if status.is_dir() => entry.open_directory().and_then(|inner| {
                    if bu_sys::mount_of(&inner)? != Some(self.mount) {
                        return Ok(());
                    }
                    self.folder(&inner)?;
                    entry.remove(true)
                }),
                Ok(_) => entry.remove(false),
                Err(e) => Err(e),
            };
            result = result.and(done);
        }
        result
    }
}
