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

/// What is known of the old root and of who hands over.
#[cfg(any(test, target_os = "linux", target_os = "breenix"))]
struct Facts<'a> {
    process: u32,
    /// The PID namespace, as its link in /proc has it.
    processes: &'a str,
    /// Whether the root is a tmpfs or a ramfs.
    in_memory: bool,
    /// The number of its mount.
    mount: u64,
}
/// The PID namespace that is there from the start, in the listing of namespaces(7). Any other one is that of a
/// container, whose root the machine around it can have too.
#[cfg(any(test, target_os = "linux", target_os = "breenix"))]
const FIRST: &str = "pid:[4026531836]";
/// File systems that keep their files in memory of their own, on a disk, or on another machine. An overlay is none
/// of them, and neither is what a program serves: those can take their files from folders of the old root.
#[cfg(any(test, target_os = "linux", target_os = "breenix"))]
const STANDING_ALONE: [&str; 43] = [
    "autofs", "bcachefs", "binfmt_misc", "bpf", "breenfs", "btrfs", "cgroup", "cgroup2", "configfs", "debugfs", "devfs", "devpts",
    "devtmpfs", "efivarfs", "erofs", "exfat", "ext2", "ext3", "ext4", "f2fs", "fusectl", "hugetlbfs", "iso9660", "jfs", "mqueue",
    "nfs", "nfs4", "nsfs", "ntfs3", "proc", "pstore", "ramfs", "rootfs", "securityfs", "selinuxfs", "squashfs", "sysfs", "tmpfs",
    "tracefs", "udf", "vfat", "virtiofs", "xfs",
];
/// Whether it is certain that nothing but the old root itself has its files, so that they can go. MOUNTS is what
/// proc_pid_mountinfo(5) describes. Another mount of the same file system, as `mount --bind` makes, shows the same
/// files, and the new root can be one.
#[cfg(any(test, target_os = "linux", target_os = "breenix"))]
fn nobody_needs(facts: &Facts, mounts: &str) -> bool {
    if (facts.process, facts.processes, facts.in_memory) != (1, FIRST, true) {
        return false;
    }
    // The number, the parent, the device, the folder of the file system that is mounted, where it is, and options. The
    // type comes after a hyphen.
    let mounts: Option<Vec<_>> = mounts
        .lines()
        .map(|line| {
            let (mount, kind) = line.split_once(" - ")?;
            let mut fields = mount.split(' ');
            let number: u64 = fields.next()?.parse().ok()?;
            Some((number, fields.nth(1)?, fields.next()?, fields.next()?, kind.split(' ').next()?))
        })
        .collect();
    let Some(mounts) = mounts else { return false };
    let Some(own) = mounts.iter().find(|mount| mount.0 == facts.mount) else { return false };
    (own.2, own.3) == ("/", "/")
        && mounts.iter().filter(|mount| mount.1 == own.1).count() == 1
        && mounts.iter().all(|mount| STANDING_ALONE.contains(&mount.4))
}

/// The root that is left, where its files are only in memory, and nobody can reach them anymore.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
struct Old {
    root: std::fs::File,
    mount: u64,
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl Old {
    /// The root, if its contents are to go.
    fn to_empty() -> std::io::Result<Option<Self>> {
        const TMPFS: i64 = 0x0102_1994;
        const RAMFS: i64 = 0x8584_58f6;
        use std::os::fd::AsFd;
        let root = std::fs::File::open("/")?;
        let Some(mount) = bu_sys::mount_of(&root)? else {
            return Ok(None);
        };
        let processes = std::fs::read_link("/proc/self/ns/pid")?;
        let facts = Facts {
            process: std::process::id(),
            processes: &processes.to_string_lossy(),
            in_memory: matches!(bu_sys::fstatfs(root.as_fd())?.f_type, TMPFS | RAMFS),
            mount,
        };
        let mounts = std::fs::read("/proc/self/mountinfo")?;
        Ok(nobody_needs(&facts, &String::from_utf8_lossy(&mounts)).then_some(Self { root, mount }))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_go_only_where_nobody_else_has_them() {
        let boot = "1 1 0:2 / / rw - rootfs rootfs rw\n21 1 0:20 / /proc rw,nosuid shared:5 - proc proc rw\n30 1 254:1 / /new rw - ext4 /dev/vda1 rw\n";
        let facts = |process, processes, in_memory| Facts { process, processes, in_memory, mount: 1 };
        let at_boot = facts(1, FIRST, true);
        assert!(nobody_needs(&at_boot, boot));
        for facts in [facts(2, FIRST, true), facts(1, "pid:[4026532198]", true), facts(1, "", true), facts(1, FIRST, false), Facts { mount: 7, ..facts(1, FIRST, true) }] {
            assert!(!nobody_needs(&facts, boot));
        }
        // Another tmpfs is another device, and one that is mounted twice is not the root.
        assert!(nobody_needs(&at_boot, &format!("{boot}31 1 0:30 / /run rw - tmpfs run rw\n32 1 0:30 /a /b rw - tmpfs run rw\n")));
        let no = [
            // The root of a container is a folder of a tmpfs that the machine around it has.
            boot.replace("0:2 / /", "0:2 /rootfs /"),
            boot.replace("0:2 / / ", "0:2 / /old "),
            // The new root, or something below it, has files of the old one: by a bind mount, an overlay, or a program.
            format!("{boot}31 30 0:2 /keep /new/keep rw - rootfs rootfs rw\n"),
            format!("{boot}31 1 0:40 / /new rw - overlay overlay rw,lowerdir=/ro,upperdir=/up,workdir=/work\n"),
            format!("{boot}31 1 0:41 / /new rw - fuse.any any rw\n"),
            format!("{boot}31 1 0:42 / /new rw - nobodyknowsfs none rw\n"),
            // Nothing is certain about these.
            format!("{boot}31 1 0:43 / /new rw\n"),
            format!("{boot}\n"),
            String::new(),
        ];
        for mounts in no {
            assert!(!nobody_needs(&at_boot, &mounts), "{mounts}");
        }
    }
}
