// Byte conversions that need unsafe code come from bu-sys.
#![forbid(unsafe_code)]
use bu_case::{Case, Fixture, Goldens, Stdout, Suite, MAX_OUTPUT};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::rc::Rc;
use std::thread;
use std::time::Duration;
use tempfile::{tempdir, NamedTempFile, TempDir};
use wait_timeout::ChildExt;
mod accounts;
mod battery;
mod container;
mod cross;
mod network;
mod tokens;
use container::{Cell, Container};
use cross::Support;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const DEBIAN: &str =
    "debian@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e";

enum Oracle {
    Brew(PathBuf),
    Debian(String, Rc<Container>),
    Linux {
        path: String,
        version: String,
        container: Rc<Container>,
        /// Whether bash follows POSIX, as the reference of psh.
        posix: bool,
    },
}

/// The pinned Linux reference image's immutable ID: `BCAPTURE_LINUX_IMAGE`
/// when set (it must already be a complete ID), else the local tag's.
fn linux_image() -> Result<String> {
    let pinned = std::env::var_os("BCAPTURE_LINUX_IMAGE");
    let reference = pinned
        .as_deref()
        .unwrap_or_else(|| std::ffi::OsStr::new("breenix-bcapture-linux"));
    let output = Command::new("docker")
        .args(["image", "inspect", "--format", "{{.Id}}"])
        .arg(reference)
        .output()?;
    let image = std::str::from_utf8(&output.stdout)?.trim();
    if !output.status.success()
        || (pinned.is_some() && reference != image)
        || !image
            .strip_prefix("sha256:")
            .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err("build breenix-bcapture-linux from linux.Dockerfile first".into());
    }
    Ok(image.into())
}

/// Whether a manual-page fixture has a mandb(8) index at its top or in one of
/// its directories, which debian.sh then builds with the reference's mandb.
fn indexed(scratch: &Path) -> Result<bool> {
    if scratch.join("index.db").is_file() {
        return Ok(true);
    }
    for entry in fs::read_dir(scratch)? {
        if entry?.path().join("index.db").is_file() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How long a command that is not a case may take.
const SETUP: Duration = Duration::from_secs(60);

fn debian_image(name: &str) -> &'static str {
    match name {
        // The optional column image adds bsdextrautils to bookworm-slim.
        "column" => option_env!("BCAPTURE_COLUMN_IMAGE").unwrap_or(DEBIAN),
        "patch" => "breenix-w2f-patch",
        "hexdump" | "hd" | "xxd" | "dos2unix" | "unix2dos" | "strings" | "getopt" => {
            "breenix-p2c-oracle"
        }
        _ => DEBIAN,
    }
}

/// `KEY=VALUE` words, and the variables whose values are not UTF-8.
type Environment<'a> = (Vec<String>, Vec<(&'a String, &'a std::ffi::OsString)>);

impl Oracle {
    fn new(binary: &str, debian: bool) -> Result<Self> {
        let name = match binary {
            "gawk" => "awk",
            "bracket" => "[",
            _ => binary,
        };
        if debian {
            let name = if name == "awk" { "gawk" } else { name };
            let container = Container::start(debian_image(name), true, false)?;
            return Ok(Self::Debian(format!("/usr/bin/{name}"), container.into()));
        }
        if matches!(name, "xargs" | "env" | "nice" | "nohup") {
            return Err(format!("{name} can launch host commands, use --debian").into());
        }
        let formula = match name {
            "bc" | "dc" => "bc",
            "find" | "locate" | "updatedb" => "findutils",
            "grep" | "egrep" | "fgrep" => "grep",
            "sed" => "gnu-sed",
            "awk" => "gawk",
            "diff" | "diff3" | "sdiff" | "cmp" => "diffutils",
            "clear" | "reset" | "tput" | "tset" => "ncurses",
            "which" => "gnu-which",
            "tree" => "tree",
            _ => "coreutils",
        };
        let executable = if matches!(
            name,
            "bc" | "dc" | "clear" | "reset" | "tput" | "tset" | "tree"
        ) {
            name.to_owned()
        } else {
            format!("g{name}")
        };
        let custom = std::env::var("HOMEBREW_PREFIX").ok();
        for prefix in custom
            .iter()
            .map(String::as_str)
            .chain(["/opt/homebrew", "/usr/local"])
        {
            let path = Path::new(prefix).join(format!("opt/{formula}/bin/{executable}"));
            if path.is_file() {
                return Ok(Self::Brew(path));
            }
        }
        Err(format!("install Homebrew {formula} for {executable}").into())
    }

    fn linux(binary: &str, container: Rc<Container>) -> Result<Self> {
        let name = match binary {
            "awk" => "gawk",
            "bracket" => "[",
            "psh" => "bash",
            "mkfs-minix" => "mkfs.minix",
            "mkfs-fat" => "mkfs.fat",
            "fsck-fat" => "fsck.fat",
            "fsck-msdos" => "fsck.msdos",
            "fsck-vfat" => "fsck.vfat",
            "mkfs-msdos" => "mkfs.msdos",
            "mklost-found" => "mklost+found",
            "cxxfilt" => "c++filt",
            "mkfs-vfat" => "mkfs.vfat",
            "mkfs-ext2" => "mkfs.ext2",
            "mkfs-ext3" => "mkfs.ext3",
            "mkfs-ext4" => "mkfs.ext4",
            "fsck-ext2" => "fsck.ext2",
            "fsck-ext3" => "fsck.ext3",
            "fsck-ext4" => "fsck.ext4",
            "fsck-minix" => "fsck.minix",
            _ => binary,
        };
        // Resolve the actual file (including administrative tools) and its
        // installed package. Some commands have no version flag.
        let mut cell = Cell::new(false);
        cell.args(["/bin/sh", "-c", include_str!("linux.sh"), "bcapture", name]);
        let at = container.directory()?;
        let info = cell.run(&container, at.path(), None, MAX_OUTPUT, SETUP)?;
        if !info.status.success() {
            return Err(format!(
                "cannot identify Linux package for {name}: {}",
                std::str::from_utf8(&info.stderr)?
            )
            .into());
        }
        let (path, version) = std::str::from_utf8(&info.stdout)?
            .trim_end()
            .split_once('\t')
            .ok_or("missing Linux tool version")?;
        if version.contains(['\t', '\n']) || !version.bytes().any(|b| b.is_ascii_digit()) {
            return Err("invalid Linux tool version".into());
        }
        if let Some(package) = version.strip_prefix("coreutils ") {
            let release = include_str!("../../../userland/COREUTILS-REFERENCE").trim();
            if package.split('-').next() != Some(release) {
                return Err(format!("expected coreutils {release}, found {version}").into());
            }
        }
        Ok(Self::Linux {
            path: path.into(),
            version: version.into(),
            container,
            posix: binary == "psh",
        })
    }

    /// The reference's container, unless it is Homebrew's.
    fn container(&self) -> Option<&Container> {
        match self {
            Self::Brew(_) => None,
            Self::Debian(_, container) | Self::Linux { container, .. } => Some(container),
        }
    }

    fn image(&self) -> &str {
        self.container().map_or("Homebrew", |c| &c.image)
    }

    /// A directory for one case. The container sees it as well.
    fn directory(&self) -> Result<TempDir> {
        self.container().map_or_else(|| Ok(tempdir()?), Container::directory)
    }

    fn name(&self) -> &str {
        self.path().rsplit('/').next().unwrap()
    }

    fn path(&self) -> &str {
        match self {
            Self::Brew(path) => path.to_str().unwrap(),
            Self::Debian(path, _) | Self::Linux { path, .. } => path,
        }
    }

    fn environment<'a>(&self, case: Option<&'a Case>) -> Result<Environment<'a>> {
        let mut env = vec![
            match self.path() {
                "/usr/sbin/mkfs" | "/usr/sbin/fsck" => "PATH=/usr/sbin:/usr/bin:/bin",
                _ => "PATH=/usr/bin:/bin",
            }
            .to_owned(),
            "HOME=.".into(),
            "TZ=UTC".into(),
        ];
        let mut locale = "C.UTF-8";
        let mut native = Vec::new();
        if let Some(case) = case {
            for (key, value) in &case.env {
                if value.to_str().is_none() {
                    if matches!(key.as_str(), "PATH" | "HOME" | "TZ" | "LC_ALL" | "TMPDIR")
                        || key.starts_with("DYLD_")
                        || key.starts_with("LD_")
                        || matches!(self, Self::Debian(..))
                    {
                        return Err(format!("unsupported native value for {key}").into());
                    }
                    native.push((key, value));
                    continue;
                }
                let value = value.to_str().unwrap();
                // The Linux image has one more locale, for message catalogs. An
                // empty value lets the other variables choose.
                let known = matches!(value, "C" | "C.UTF-8")
                    || matches!(self, Self::Linux { .. }) && matches!(value, "" | "fr_FR.UTF-8");
                if key == "LC_ALL" && known {
                    locale = value;
                } else if key == "PATH" && value == "." && matches!(self, Self::Linux { .. }) {
                    // The case's own folder: what a command says when it finds no other program.
                    env[0] = "PATH=.".into();
                } else if matches!(key.as_str(), "PATH" | "HOME" | "TZ" | "LC_ALL") {
                    if !env.contains(&format!("{key}={value}")) {
                        return Err(format!("cannot override {key}").into());
                    }
                } else if key == "TMPDIR" {
                    return Err("TMPDIR is reserved for scratch files".into());
                } else if key.starts_with("DYLD_") || key.starts_with("LD_") {
                    return Err("loader variables are unsupported".into());
                } else {
                    env.push(format!("{key}={value}"));
                }
            }
        }
        env.push(format!("LC_ALL={locale}"));
        Ok((env, native))
    }

    /// Homebrew's program, in the Mac's sandbox.
    fn brew(&self, path: &Path, scratch: &Path, case: Option<&Case>) -> Result<Command> {
        let (env, native) = self.environment(case)?;
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.current_dir(scratch).env_clear().envs(native);
        for entry in env {
            let (key, value) = entry.split_once('=').unwrap();
            cmd.env(key, value);
        }
        // Keep sort's spill files out of the fixture directory.
        let tmp = scratch.with_file_name("tmp");
        cmd.env("TMPDIR", &tmp)
            .arg("-D")
            .arg(format!("ORACLE={}", path.canonicalize()?.display()))
            .arg("-D")
            .arg(format!("TMP={}", tmp.display()))
            .arg("-D")
            .arg(format!("ROOT={}", scratch.display()))
            .arg("-p")
            .arg(
                r#"(version 1)
                (allow default)
                (deny network* process-fork process-exec file-write*)
                (allow process-exec (literal (param "ORACLE")))
                (allow file-write* (subpath (param "ROOT"))
                    (subpath (param "TMP")) (literal "/dev/null"))"#,
            )
            .arg(path);
        Ok(cmd)
    }

    /// The command of a case, or of a version probe, in the reference's container.
    fn cell(
        &self,
        container: &Container,
        scratch: &Path,
        case: Option<&Case>,
        support: Option<&Support>,
    ) -> Result<Cell> {
        let (env, native) = self.environment(case)?;
        let path = self.path();
        // The cases of a shell, info, mail, and watchdog also run the scripts in their fixtures, and
        // access(2) finds no file executable on a noexec mount, so
        // the program `which` would report none.
        // The loader must be able to map executable segments of the
        // trusted version fixture even when tracing dependencies.
        let process = case.is_some_and(|c| c.env.contains_key("BTEST_PROCESS"));
        if process && !matches!(self, Self::Linux { .. }) {
            return Err("process fixtures require --linux".into());
        }
        let mut cell = Cell::new(
            process
                || matches!(self.name(), "bash" | "dash" | "info" | "mail" | "run-parts" | "watchdog" | "which")
                || self.name() == "ldd" && case.is_some_and(|c| c.id == "versions"),
        );
        // Only these shadow tools need chroot into the private copy.
        if accounts::rooted(self.name())
            && case.is_some_and(|c| accounts::fixture_root(&c.argv))
        {
            cell.capabilities(&["SYS_CHROOT"]);
        }
        // PAM needs its binary modules outside the scratch tree.
        // Put the fixture at the root of this disposable container.
        let account_root = accounts::etc_fixture(self.name())
            && case.is_some_and(|c| accounts::fixture_root(&c.argv));
        if account_root {
            cell.tmpfs("/etc", "mode=0755,size=4m");
        }
        // traceroute -T and -P send their own packets, inside the cell's loopback alone.
        if self.name() == "traceroute"
            && case.is_some_and(|c| matches!(c.id.as_str(), "tcp" | "answer" | "protocol"))
        {
            cell.capabilities(&["NET_RAW"]);
        }
        // Both daemons lock their pid file, including in no-action mode.
        if matches!(
            path,
            "/usr/sbin/watchdog" | "/opt/sysvinit-core/usr/sbin/shutdown"
        ) {
            cell.tmpfs("/run", "mode=0755,size=1m");
        }
        // The privilege commands change identity only as root. A
        // BTEST_ROOT case gets the two identity capabilities and the
        // audit write PAM needs, a private /run for sudo's records,
        // and a host name that resolves, as the guest's does.
        // A BTEST_UNPRIVILEGED case runs as an ordinary account, as btest
        // runs it, without them. So do telinit's cases, which btest runs that
        // way: telinit answers root and other callers differently.
        // losetup's cases name the free device, and only root may open it.
        cell.set_id = case.is_some_and(|c| c.env.get("BTEST_INSTALLED").is_some_and(|v| v == "1"));
        let unprivileged = matches!(self.name(), "telinit" | "losetup")
            || cell.set_id
            || case
                .is_some_and(|c| c.env.get("BTEST_UNPRIVILEGED").is_some_and(|v| v == "1"));
        // In a BTEST_INSTALLED case an ordinary account starts the program, whose
        // set-user-ID bit gives it the same.
        if matches!(
            self.name(),
            "su" | "runuser" | "sudo" | "sudoedit" | "visudo" | "login" | "sulogin"
        ) && case.is_some_and(|c| c.env.get("BTEST_ROOT").is_some_and(|v| v == "1"))
            && !unprivileged
            || cell.set_id
        {
            cell.capabilities(&["SETUID", "SETGID", "AUDIT_WRITE"]);
            cell.tmpfs("/run", "mode=0755,size=1m");
            cell.hostname = "localhost";
            // sudoedit keeps its copies there.
            if matches!(self.name(), "sudo" | "sudoedit") {
                cell.tmpfs("/var/tmp", "mode=1777,size=1m");
            }
        }
        // acct(2) needs CAP_SYS_PACCT, which root holds on the guest.
        // A BTEST_ROOT case of accton gets that one capability back.
        if self.name() == "accton"
            && case.is_some_and(|c| c.env.get("BTEST_ROOT").is_some_and(|v| v == "1"))
            && !unprivileged
        {
            cell.capabilities(&["SYS_PACCT"]);
        }
        // FIFREEZE and FITHAW need CAP_SYS_ADMIN, which root holds on
        // the guest. A BTEST_ROOT case of fsfreeze gets it back; its
        // cases name only the container's tmpfs and procfs, which
        // cannot be frozen.
        if self.name() == "fsfreeze"
            && case.is_some_and(|c| c.env.get("BTEST_ROOT").is_some_and(|v| v == "1"))
            && !unprivileged
        {
            cell.capabilities(&["SYS_ADMIN"]);
        }
        // A daemon of rsync that root starts gives up its groups, for
        // which setgroups(2) wants CAP_SETGID.
        if self.name() == "rsync"
            && case
                .and_then(|c| c.env.get("RSYNC_CONNECT_PROG")?.to_str())
                .is_some_and(|v| v.starts_with("sh ./serve "))
        {
            cell.capabilities(&["SETGID"]);
        }
        // unshare and nsenter need CAP_SYS_ADMIN for namespaces and
        // mounts, CAP_SETFCAP to map user 0 (user_namespaces(7)), and
        // CAP_SYS_CHROOT for a root directory. setpriv needs
        // CAP_SETPCAP for its bounding set. All three change IDs. Root
        // holds these on the guest, so a BTEST_ROOT case gets them back.
        if case.is_some_and(|c| c.env.get("BTEST_ROOT").is_some_and(|v| v == "1"))
            && !unprivileged
        {
            match self.name() {
                "unshare" | "nsenter" => {
                    cell.capabilities(&["SYS_ADMIN", "SETFCAP", "SETUID", "SETGID", "SYS_CHROOT"]);
                }
                // chroot changes the root directory, then both IDs.
                "chroot" => {
                    cell.capabilities(&["SYS_CHROOT", "SETUID", "SETGID"]);
                }
                "setpriv" => {
                    cell.capabilities(&["SETPCAP", "SETUID", "SETGID"]);
                }
                _ => {}
            }
        }
        // The Docker host's loop devices are not the container's: hide
        // them, so losetup lists none, and one in /dev is free.
        if self.name() == "losetup" {
            cell.tmpfs("/sys/block", "ro,size=4k");
            cell.loop_device = true;
        }
        // ISC cron creates its validation temporary even for -n.
        if path == "/usr/bin/crontab" {
            cell.tmpfs("/var/spool/cron", "mode=0700,size=2m");
            cell.tmpfs("/var/spool/cron/crontabs", "mode=0700,size=2m");
        }
        // chmem and chcpu have no option for another sysfs, and write to
        // it: a BTEST_ACCOUNTS case gives them the fixture's own copy.
        if matches!(self.name(), "chmem" | "chcpu")
            && case.is_some_and(|c| c.env.get("BTEST_ACCOUNTS").is_some_and(|v| v == "1"))
        {
            let sys = scratch.join("sys").canonicalize()?;
            if !sys.starts_with(scratch.canonicalize()?) || !sys.is_dir() {
                return Err("invalid sysfs fixture".into());
            }
            // A tree case records what was written, in its own directory.
            for dst in ["/sys", "/work/sys"] {
                cell.mount(container, &sys, dst, "X-mount.mkdir")?;
            }
        }
        // htop has no option for another root either: a case with HTOP_ROOT gives
        // the fixture's to ours, and here the same files are mounted. The original
        // takes the owner of a process's directory for the process's user.
        if self.name() == "htop" && case.is_some_and(|c| c.env.contains_key("HTOP_ROOT")) {
            for name in ["proc", "sys/devices/system/cpu", "etc/passwd"] {
                cell.mount_fixture(name, "ro");
            }
            for entry in fs::read_dir(scratch.join("proc"))? {
                let entry = entry?;
                let status = fs::read_to_string(entry.path().join("status")).unwrap_or_default();
                let line = status.lines().find_map(|l| l.strip_prefix("Uid:"));
                let Some(user) = line.and_then(|l| l.split_whitespace().nth(1)) else {
                    continue;
                };
                let process = format!("proc/{}", entry.file_name().to_string_lossy());
                cell.mount_fixture(&process, &format!("rw,X-mount.owner={user}"));
            }
        }
        // A fixture of top with memory nodes gives those and the counts of its processors.
        if self.name() == "top" && scratch.join("0/sys/devices/system/node").is_dir() {
            for name in ["sys/devices/system", "proc/stat"] {
                let source = scratch.join("0").join(name);
                cell.mount(container, &source, &format!("/{name}"), "ro")?;
            }
        }
        let mut mount = |src: &Path, dst: &str| cell.mount(container, src, dst, "ro");
        // lastlog -R requires chroot. Keep the capability set empty
        // and supply the two databases at the container's root.
        if path == "/opt/records/lastlog" && scratch.join("var/log/lastlog").exists() {
            for db in ["etc/passwd", "var/log/lastlog"] {
                let file = scratch.join(db).canonicalize()?;
                if !file.starts_with(scratch.canonicalize()?) || !file.is_file() {
                    return Err("invalid lastlog database fixture".into());
                }
                mount(&file, &format!("/{db}"))?;
            }
        }
        // btest runs a BTEST_ACCOUNTS case in its own directory as the
        // root directory. The reference reads the same three account
        // files from the fixture in place of the image's.
        let fixture = matches!(self.name(), "expiry" | "lslogins")
            && case.is_some_and(|c| accounts::fixture_root(&c.argv));
        if fixture
            || case.is_some_and(|c| c.env.get("BTEST_ACCOUNTS").is_some_and(|v| v == "1"))
        {
            for file_name in ["etc/passwd", "etc/group", "etc/shadow"] {
                let db = if fixture {
                    format!("db/{file_name}")
                } else {
                    file_name.to_owned()
                };
                let file = scratch.join(db).canonicalize()?;
                if !file.starts_with(scratch.canonicalize()?) || !file.is_file() {
                    return Err("invalid account fixture".into());
                }
                mount(&file, &format!("/{file_name}"))?;
            }
            // getsubids, newuidmap, and newgidmap read the subordinate
            // ID files, subuid(5) and subgid(5), and swapon and swapoff
            // fstab(5) and the kernel's list of swap areas (proc(5)). A
            // fixture may supply these beside the three.
            let more: &[&str] = match self.name() {
                "swapon" | "swapoff" => &["etc/fstab", "proc/swaps"],
                _ => &["etc/subuid", "etc/subgid"],
            };
            for file_name in more {
                let Ok(file) = scratch.join(file_name).canonicalize() else {
                    continue;
                };
                if fixture || !file.starts_with(scratch.canonicalize()?) || !file.is_file() {
                    return Err("invalid account fixture".into());
                }
                mount(&file, &format!("/{file_name}"))?;
            }
        }
        if account_root {
            let driver = scratch.with_file_name("account-root.sh");
            fs::write(&driver, include_bytes!("account-root.sh"))?;
            mount(&driver, "/account-root.sh")?;
        }
        if process {
            let driver = scratch.with_file_name("process.pl");
            fs::write(&driver, include_bytes!("process.pl"))?;
            mount(&driver, "/process.pl")?;
        }
        let tree = case.is_some_and(|c| !c.tree.is_empty());
        if tree {
            let (driver, manifest) = support
                .and_then(|s| s.tree.as_ref())
                .ok_or("missing tree driver")?;
            mount(driver, "/tree")?;
            mount(manifest, "/manifest.json")?;
        }
        let encoder = format!("/encoder/{}", self.name());
        let path = if case.is_some_and(|c| c.cross_decode) {
            mount(
                support
                    .and_then(|s| s.encoder.as_deref())
                    .ok_or("missing encoder")?,
                &encoder,
            )?;
            encoder.as_str()
        } else {
            path
        };
        // mandb(8) as root tries to change ownership of the manpath.
        // Use the unprivileged UID/GID from Debian Policy §9.2.2.
        // locate and sendmail drop group privileges when invoked as root.
        // chown's --from filter needs an unprivileged fixture owner.
        if path == "/usr/bin/chown"
            || (path == "/usr/bin/man" && scratch.join("whatis").is_file())
            || (matches!(self.name(), "apropos" | "whatis" | "accessdb" | "catman")
                && indexed(scratch)?)
            || matches!(
                path,
                "/usr/bin/locate" | "/usr/bin/mandb" | "/usr/sbin/sendmail"
            )
            || unprivileged
        {
            cell.nobody = true;
        }
        if self.name() == "strace" && case.is_some() {
            let calls = std::env::var_os("BCAPTURE_CALLS")
                .ok_or("set BCAPTURE_CALLS to the program that makes the calls (see README)")?;
            cell.mount(container, Path::new(&calls), "/usr/bin/calls", "ro")?;
        }
        let peer = case.filter(|c| c.env.contains_key("LOOPBACK_PEER"));
        if peer.is_some() {
            let driver = std::env::var_os("BCAPTURE_PEER")
                .ok_or("set BCAPTURE_PEER to the Linux peer driver")?;
            cell.mount(container, Path::new(&driver), "/peer", "ro")?;
        }
        let script = case.and_then(|c| c.script.as_ref());
        if script.is_some() {
            if !matches!(self, Self::Linux { .. }) {
                return Err("terminal steps require --linux".into());
            }
            let driver = std::env::var_os("BCAPTURE_PTY")
                .ok_or("set BCAPTURE_PTY to the Linux terminal driver (see README)")?;
            cell.mount(container, Path::new(&driver), "/pty", "ro")?;
        }
        if matches!(case.map(|c| c.stdout), Some(Stdout::Prefix(_))) {
            let driver = scratch.with_file_name("prefix.pl");
            fs::write(&driver, include_bytes!("prefix.pl"))?;
            cell.mount(container, &driver, "/prefix.pl", "ro")?;
        }
        cell.mount(container, scratch, "/fixture", "ro")?;
        cell.args(["/bin/sh", "-c", include_str!("debian.sh"), path])
            .args(env);
        for (key, value) in native {
            cell.arg("--bcapture-env")
                .arg(format!("{key}={}", octal(value.as_encoded_bytes())));
        }
        if let Some(case) = case {
            // The wrapper reopens stdout read-only, as btest and
            // breplay do, so the reference's writes fail with EBADF.
            if matches!(case.stdout, Stdout::Closed) {
                if script.is_some() {
                    return Err("closed stdout requires direct pipes".into());
                }
                cell.arg("--bcapture-closed");
            }
            if let Some(peer) = peer {
                // The fixtures know a case by the name of our program.
                cell.arg("/peer").arg(bu_case::renamed::ours(self.name())).arg(&peer.id);
            }
            if let Some(script) = script {
                // The terminal's status goes first and the tree last,
                // so the recorder runs the driver.
                if tree {
                    cell.arg("/tree").arg(&case.id);
                }
                cell.arg("/pty")
                    .arg(case.timeout.as_millis().to_string())
                    .arg(&script.json);
            } else {
                cell.args(["/usr/bin/timeout", "-s", "KILL"])
                    .arg(format!("{}s", case.timeout.as_secs_f64()));
                if process {
                    cell.args(["/usr/bin/perl", "/process.pl"]);
                }
                if let Stdout::Prefix(n) = case.stdout {
                    cell.args(["/usr/bin/perl", "/prefix.pl"]).arg(n.to_string());
                }
                if tree {
                    cell.arg("/tree").arg(&case.id);
                }
            }
        }
        if case.is_some() {
            if account_root {
                cell.args(["/bin/sh", "/account-root.sh"]);
            }
            cell.arg(path).arg("--bcapture-args");
        } else {
            cell.arg(path);
        }
        Ok(cell)
    }

    fn version(&self) -> Result<String> {
        if let Self::Linux { version, .. } = self {
            return Ok(format!("{} {}\t{version}", self.image(), self.name()));
        }
        let ncurses = matches!(self.name(), "clear" | "reset" | "tput" | "tset");
        // test treats --version as an expression. Its companion [ in the
        // same coreutils installation reports the release.
        let companion;
        let reporter = if matches!(self.name(), "test" | "gtest") {
            companion = match self {
                Self::Debian(_, container) => Self::Debian("/usr/bin/[".into(), container.clone()),
                _ => Self::new("bracket", false)?,
            };
            &companion
        } else {
            self
        };
        let flag = if ncurses {
            "-V"
        } else if self.name() == "xxd" {
            "-v"
        } else {
            "--version"
        };
        let tmp = reporter.directory()?;
        let scratch = scratch_tree(tmp.path())?;
        let output = match reporter {
            Self::Brew(path) => reporter.brew(path, &scratch, None)?.arg(flag).output()?,
            Self::Debian(_, container) | Self::Linux { container, .. } => {
                let mut cell = reporter.cell(container, &scratch, None, None)?;
                cell.arg(flag).run(container, tmp.path(), None, MAX_OUTPUT, SETUP)?
            }
        };
        let banner = std::str::from_utf8(
            if matches!(self.name(), "xxd" | "dos2unix" | "unix2dos") && output.stdout.is_empty() {
                &output.stderr
            } else {
                &output.stdout
            },
        )?;
        let version = banner.lines().next().unwrap_or("");
        let dd_prefix = "dd (coreutils) ";
        let verified = if matches!(self.name(), "cal" | "hexdump" | "hd" | "getopt") {
            version.contains("util-linux")
        } else if matches!(self.name(), "dos2unix" | "unix2dos" | "xxd") {
            version.starts_with(&format!("{} ", self.name()))
        } else if ncurses {
            version.starts_with("ncurses ")
        } else if matches!(self.name(), "bc" | "dc") {
            version.starts_with(&format!("{} ", self.name()))
                && banner.contains("Free Software Foundation")
        } else if matches!(self, Self::Debian(..)) && matches!(self.name(), "column" | "rev") {
            version.starts_with(&format!("{} from util-linux ", self.name()))
        } else if self.name() == "getconf" {
            version.starts_with("getconf (Debian GLIBC ")
                || version.starts_with("getconf (GNU libc) ")
        } else if self.name() == "tree" {
            version.starts_with("tree v")
        } else if matches!(self.name(), "dd" | "gdd") && version.starts_with(dd_prefix) {
            // Some dd releases omit the vendor. Require the exact release
            // reported by GNU cp alongside this executable.
            let cp = match self {
                Self::Brew(path) => Self::Brew(path.with_file_name("gcp")),
                Self::Debian(_, container) | Self::Linux { container, .. } => {
                    Self::Debian("/usr/bin/cp".into(), container.clone())
                }
            };
            cp.version()?.ends_with(&format!(
                "cp (GNU coreutils) {}",
                &version[dd_prefix.len()..]
            ))
        } else {
            version.contains("GNU")
        };
        // GNU false returns failure even when printing its version.
        let expected = i32::from(matches!(self.name(), "false" | "gfalse"));
        if output.status.code() != Some(expected)
            || !verified
            || !version.bytes().any(|b| b.is_ascii_digit())
        {
            return Err(format!(
                "cannot verify {} {} ({}, {version:?}): {}",
                if ncurses { "ncurses" } else { "GNU" },
                self.name(),
                output.status,
                String::from_utf8_lossy(&output.stderr)
            )
            .into());
        }
        Ok(format!("{} {}\t{version}", self.image(), self.name()))
    }
}

fn scratch_tree(parent: &Path) -> io::Result<PathBuf> {
    let work = parent.join("work");
    fs::create_dir(&work)?;
    fs::create_dir(parent.join("tmp"))?;
    work.canonicalize()
}

fn drain(reader: impl Read, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(limit as u64).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_OUTPUT {
        return Err(io::Error::other("output exceeds 1 MiB"));
    }
    Ok(bytes)
}

fn octal(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut word = String::new();
    for byte in bytes {
        write!(word, "\\{byte:03o}").unwrap();
    }
    word
}

// APFS rejects non-UTF-8 directory entries. Stage regular files under
// temporary names and rename them only inside the disposable tmpfs.
fn stage_fixture(spec: &str, root: &Path, debian: bool) -> Result<Vec<(String, String)>> {
    use bu_case::json::Json;
    let original = Fixture::parse(spec)?;
    let mut moves = Vec::new();
    if debian {
        let mut json = Json::parse(spec)?;
        let Json::Object(fields) = &mut json else {
            unreachable!()
        };
        let Some(Json::Array(entries)) = fields.get_mut("entries") else {
            unreachable!()
        };
        for (index, entry) in entries.iter_mut().enumerate() {
            let Json::Object(fields) = entry else {
                unreachable!()
            };
            let Some(Json::Object(path)) = fields.get("path") else {
                continue;
            };
            let Some(Json::String(hex)) = path.get("hex") else {
                unreachable!()
            };
            // Fixture::parse has already validated the hex, the relative
            // components, uniqueness, and every parent directory.
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if std::str::from_utf8(&bytes).is_ok() {
                continue;
            }
            if !matches!(fields.get("kind"),Some(Json::String(k)) if k=="file") {
                return Err("Debian native fixture names require regular files".into());
            }
            let temp = format!(".bcapture-file-{index}");
            fields.insert("path".into(), Json::String(temp.clone()));
            moves.push((temp, octal(&bytes)));
        }
        if !moves.is_empty() {
            Fixture::parse(&json.to_string())?.materialize(root)?;
            return Ok(moves);
        }
    }
    original.materialize(root)?;
    Ok(moves)
}

/// Run a case of a Homebrew program and collect what it wrote.
fn capture_brew(mut cmd: Command, case: &Case, input: Option<File>) -> Result<Output> {
    let stdout = match case.stdout {
        Stdout::Closed => Stdio::from(io::pipe()?.0),
        _ => Stdio::piped(),
    };
    let mut child = cmd
        .args(&case.argv)
        .stdin(input.map_or_else(Stdio::null, Stdio::from))
        .stdout(stdout)
        .stderr(Stdio::piped())
        .spawn()?;
    let limit = match case.stdout {
        Stdout::Prefix(n) => n,
        _ => MAX_OUTPUT + 1,
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take().unwrap();
    // Drop the prefix pipe immediately after the requested bytes, before waiting for SIGPIPE.
    let out = thread::spawn(move || stdout.map_or(Ok(Vec::new()), |r| drain(r, limit)));
    let err = thread::spawn(move || drain(stderr, MAX_OUTPUT + 1));
    let Some(status) = child.wait_timeout(case.timeout)? else {
        child.kill()?;
        child.wait()?;
        return Err("oracle timed out".into());
    };
    Ok(Output {
        status,
        stdout: out.join().unwrap()?,
        stderr: err.join().unwrap()?,
    })
}

fn capture(
    suite: &Path,
    oracle: &Oracle,
    case: &Case,
    support: Option<&Support>,
) -> Result<Goldens> {
    if oracle.name() == "gfind"
        && case.argv.iter().any(|arg| {
            matches!(
                arg.to_str().unwrap_or_default(),
                "-exec" | "-execdir" | "-ok" | "-okdir"
            )
        })
    {
        return Err("find actions requiring subprocesses need --debian".into());
    }
    if case.argv.iter().any(|arg| {
        matches!(
            arg.to_str().unwrap_or_default(),
            "--help" | "--hel" | "--he" | "--h" | "-help"
        ) || (oracle.name() == "gawk" && arg == "-h")
    }) {
        return Err("write help cases manually".into());
    }
    let tmp = oracle.directory()?;
    let root = scratch_tree(tmp.path())?;
    let mut moves = Vec::new();
    if let Some(name) = &case.fixture {
        let spec = fs::read_to_string(suite.join("fixtures").join(format!("{name}.json")))?;
        moves = stage_fixture(&spec, &root, !matches!(oracle, Oracle::Brew(_)))?;
    }
    let input = suite.join("inputs").join(format!("{}.in", case.input_id()));
    let input = if let Some(spec) = &case.fuzz {
        use std::io::Seek;
        let mut file = tempfile::tempfile()?;
        file.write_all(&spec.input(&input)?)?;
        file.rewind()?;
        Some(file)
    } else {
        match File::open(input) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        }
    };
    let (container_args, prefixes) = match oracle {
        Oracle::Brew(_) => (case.argv.clone(), Vec::new()),
        _ => accounts::absolute_prefix(oracle.name(), &case.argv),
    };
    let tree = !case.tree.is_empty();
    let output = match oracle {
        Oracle::Brew(path) => capture_brew(oracle.brew(path, &root, Some(case))?, case, input)?,
        Oracle::Debian(_, container) | Oracle::Linux { container, .. } => {
            let mut cell = oracle.cell(container, &root, Some(case), support)?;
            for (src, dst) in moves {
                cell.arg("m").arg(src).arg(dst);
            }
            cell.arg("a");
            if case.script.is_some() {
                cell.arg(
                    if suite
                        .join("inputs")
                        .join(format!("{}.in", case.id))
                        .try_exists()?
                    {
                        "spipe"
                    } else {
                        "stty"
                    },
                );
            }
            if matches!(oracle, Oracle::Linux { posix: true, .. }) {
                // bash(1): follow POSIX where the default behavior differs.
                cell.arg("s--posix");
            }
            // Docker serializes argv as JSON. Encode malformed arguments
            // before crossing that boundary. The wrapper restores each word.
            for arg in container_args.as_slice() {
                if let Some(text) = arg.to_str() {
                    cell.arg(format!("s{text}"));
                } else {
                    cell.arg(format!("b{}", octal(arg.as_encoded_bytes())));
                }
            }
            let keep = match case.stdout {
                Stdout::Prefix(n) => n,
                _ if tree => 2 * MAX_OUTPUT + 9,
                _ => MAX_OUTPUT + 1,
            };
            cell.run(container, tmp.path(), input, keep, case.timeout)?
        }
    };
    let (status, mut out, mut raw) = (output.status, output.stdout, output.stderr);
    if raw.len() > MAX_OUTPUT || out.len() > MAX_OUTPUT && !tree {
        return Err("output exceeds 1 MiB".into());
    }
    accounts::restore(&mut raw, &prefixes);
    let tree = if tree {
        let end = out.len().checked_sub(8).ok_or("missing tree frame")?;
        let size = u64::from_le_bytes(out[end..].try_into()?) as usize;
        let start = end.checked_sub(size).ok_or("invalid tree frame")?;
        if size > MAX_OUTPUT || start > MAX_OUTPUT {
            return Err("output or tree exceeds 1 MiB".into());
        }
        out.truncate(end);
        Some(out.split_off(start))
    } else {
        None
    };
    accounts::restore(&mut out, &prefixes);
    let diagnostic = String::from_utf8_lossy(&raw);
    // Without SELinux, writing security.selinux needs CAP_SYS_ADMIN, which
    // the container drops as the guest's unprivileged account lacks it
    // (xattr(7)). That refusal is chcon's answer, not the sandbox's.
    let label_refusal = |line: &str| {
        oracle.name() == "chcon"
            && line.starts_with("chcon: failed to change context of ")
            && line.ends_with(": Operation not permitted")
    };
    // A BTEST_UNPRIVILEGED case runs as the guest's ordinary account, which
    // the kernel refuses an interface rename and a multicast change
    // (CAP_NET_ADMIN, netdevice(7)) and a packet socket (CAP_NET_RAW,
    // packet(7)). Those refusals are the commands' answers to that account.
    let unprivileged = case.env.get("BTEST_UNPRIVILEGED").is_some_and(|v| v == "1");
    let privilege_refusal = |line: &str| {
        let line = line.strip_prefix(oracle.path()).unwrap_or(line);
        unprivileged
            && match oracle.name() {
                "nameif" => line.starts_with("cannot change name of ") && line.ends_with(": Operation not permitted"),
                "ipmaddr" | "iptunnel" => line == "ioctl: Operation not permitted",
                "arping" => line == ": socket: Operation not permitted" || line == "arping: socket: Operation not permitted",
                _ => false,
            }
    };
    if diagnostic.lines().any(|line| {
        line.contains("Operation not permitted") && !label_refusal(line) && !privilege_refusal(line)
    })
        || diagnostic.contains("Read-only file system")
        // chroot names a command that is not there, which a case may ask for.
        || oracle.name() != "chroot" && diagnostic.contains("failed to run command")
    {
        return Err(format!("possible sandbox restriction: {diagnostic}").into());
    }
    if [&out, &raw].iter().any(|stream| {
        stream
            .split(|&b| b == b'\n')
            .any(|line| line.starts_with(b"Usage: ") || line.starts_with(b"usage: "))
    }) {
        return Err("usage text must be written manually".into());
    }
    let sigpipe = !matches!(oracle, Oracle::Brew(_))
        && matches!(case.stdout, Stdout::Prefix(_))
        && status.code() == Some(141);
    // runcon(1) exits 125 when it fails itself, which on a kernel without
    // SELinux is every run. Its own diagnostic, named as it was invoked,
    // starts the output.
    let runcon_failure = oracle.name() == "runcon"
        && status.code() == Some(125)
        && (raw.starts_with(b"runcon: ")
            || raw.starts_with(format!("{}: ", oracle.path()).as_bytes()));
    // So do chroot(1) and nice(1), and with 126 or 127 for a command that they
    // cannot run.
    let runner_failure = matches!(oracle.name(), "chroot" | "nice")
        && matches!(status.code(), Some(125..=127))
        && raw.starts_with(format!("{}: ", oracle.name()).as_bytes());
    // iptunnel exits 255 for an address, a number, or a device it refuses,
    // after a diagnostic.
    let iptunnel_failure =
        oracle.name() == "iptunnel" && status.code() == Some(255) && !raw.is_empty();
    // swapon and swapoff exit 255 for an area they cannot use or find, after a
    // diagnostic.
    let swap_failure =
        matches!(oracle.name(), "swapon" | "swapoff") && status.code() == Some(255) && raw.starts_with(b"swapo");
    if !matches!(oracle, Oracle::Brew(_))
        && !sigpipe
        && !runcon_failure
        && !runner_failure
        && !iptunnel_failure
        && !swap_failure
        && !matches!(status.code(), Some(0..=123))
    {
        return Err(format!(
            "container or command failed ({status}): {}",
            String::from_utf8_lossy(&raw)
        )
        .into());
    }
    let status = if sigpipe {
        "signal:13".to_owned()
    } else if case.script.is_some() {
        let end = out
            .iter()
            .position(|&b| b == b'\n')
            .ok_or("missing PTY status")?;
        let record = std::str::from_utf8(&out[..end])?
            .strip_prefix("status ")
            .ok_or("invalid PTY status")?
            .to_owned();
        out.drain(..=end);
        record
    } else {
        match status.code() {
            Some(code) => code.to_string(),
            None => format!("signal:{}", status.signal().ok_or("unknown status")?),
        }
    };
    let err = bu_case::normalize_stderr(&raw, Path::new(oracle.path()));
    if let Some(spec) = &case.fuzz {
        if status != spec.status.to_string() {
            return Err(format!("expected fuzz status {}, got {status}", spec.status).into());
        }
    }
    Ok(Goldens {
        out,
        err,
        status,
        tree,
    })
}

/// A new file in `golden`, with the mode that any program gives a file. tempfile's own mode is for its owner alone.
fn golden_file(golden: &Path) -> io::Result<NamedTempFile> {
    tempfile::Builder::new().permissions(fs::Permissions::from_mode(0o666)).tempfile_in(golden)
}

/// The rows of a manifest by their IDs.
fn rows(manifest: &str) -> Result<HashMap<String, String>> {
    use bu_case::json::Json;
    let Json::Object(mut suite) = Json::parse(manifest)? else {
        return Err("expected a suite".into());
    };
    let Some(Json::Array(cases)) = suite.remove("cases") else {
        return Err("expected cases".into());
    };
    let row = |case: Json| {
        let text = case.to_string();
        let Json::Object(mut fields) = case else { return None };
        let Some(Json::String(id)) = fields.remove("id") else { return None };
        Some((id, text))
    };
    Ok(cases.into_iter().filter_map(row).collect())
}

/// Whether a case has no golden yet, or its row, input, or fixture is not the one of the last commit.
fn changed<'a>(
    dir: &Path,
    manifest: &str,
    recorded: &'a HashMap<&str, &str>,
) -> Result<impl Fn(&Case) -> bool + 'a> {
    let git = |args: &[&str]| -> Result<String> {
        let output = Command::new("git").current_dir(dir).args(args).output()?;
        // Outside a repository, or in a new suite, every case is new.
        Ok(if output.status.success() { String::from_utf8(output.stdout)? } else { String::new() })
    };
    let committed = git(&["show", "HEAD:./manifest.json"])?;
    let old = if committed.is_empty() { HashMap::new() } else { rows(&committed)? };
    let new = rows(manifest)?;
    let status = git(&["status", "--porcelain", "-z", "--no-renames", "--untracked-files=all", "--", "inputs", "fixtures"])?;
    let touched: Vec<PathBuf> = status.split('\0').filter_map(|line| line.get(3..)).map(PathBuf::from).collect();
    Ok(move |case: &Case| {
        let id = case.input_id();
        !recorded.contains_key(case.id.as_str())
            || old.get(id) != new.get(id)
            || touched.iter().any(|path| {
                path.ends_with(format!("inputs/{id}.in"))
                    || case.fixture.as_ref().is_some_and(|name| path.ends_with(format!("fixtures/{name}.json")))
            })
    })
}

/// Keep these cases of the suite, and those that share a private network with one, because they record it together.
fn select(dir: &Path, suite: &mut Suite, wanted: impl Fn(&Case) -> bool) -> Result<()> {
    let mut networks = HashSet::new();
    for name in suite.cases.iter().filter(|case| wanted(case)).filter_map(|case| case.fixture.clone()) {
        let path = dir.join("fixtures").join(format!("{name}.json"));
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if text.contains("\"network.sh\"") {
            networks.insert(name);
        }
    }
    suite.cases.retain(|case| wanted(case) || case.fixture.as_ref().is_some_and(|name| networks.contains(name)));
    Ok(())
}

mod revisions;
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let [linux, battery, dir] = args.as_slice() {
        if linux == "--linux" && battery == "--battery" {
            return battery::capture(Path::new(dir));
        }
    }
    let (flag, decoder, rest) = match args.as_slice() {
        [linux, cross, decoder, rest @ ..] if linux == "--linux" && cross == "--cross-decode" => (
            Some("--linux"),
            Some(decoder.to_str().ok_or("invalid decoder name")?),
            rest,
        ),
        [flag, rest @ ..] if flag == "--debian" || flag == "--linux" => (flag.to_str(), None, rest),
        rest => (None, None, rest),
    };
    let (dir, wanted) = match rest {
        [dir, wanted @ ..] if !dir.as_encoded_bytes().starts_with(b"-") => (Path::new(dir), wanted),
        _ => {
            return Err(
                "usage: bcapture [--linux [--cross-decode DECODER]|--debian] SUITE_DIR [--all|CASE ...]\n       bcapture --linux --battery BATTERY_DIR".into(),
            )
        }
    };
    let manifest = fs::read_to_string(dir.join("manifest.json"))?;
    let mut suite = Suite::parse(&manifest)?;
    if !suite.cases.iter().any(|c| c.source == "gnu") {
        return Err("suite has no GNU cases".into());
    }
    let debian = flag == Some("--debian");
    // Keep recaptures of pinned suites on Linux even when the caller
    // omits the backend flag. Standalone backend probes have no record.
    let record = dir.join("golden/ORACLE");
    let previous = if record.try_exists()? {
        fs::read_to_string(&record)?
    } else {
        String::new()
    };
    let coreutils = previous.contains("\tcoreutils ");
    // The rows of the cases that this run does not capture stay. A manual case's
    // names the reference command line and why bcapture cannot run it.
    let recorded: HashMap<&str, &str> = previous
        .lines()
        .filter_map(|row| Some((row.split_once('\t')?.0, row)))
        .collect();
    let ids: Vec<String> = suite.cases.iter().map(|case| case.id.clone()).collect();
    suite.cases.retain(|case| case.source == "gnu");
    let total = suite.cases.len();
    if wanted.is_empty() {
        let changed = changed(dir, &manifest, &recorded)?;
        select(dir, &mut suite, changed)?;
        if suite.cases.is_empty() {
            return Err("no case is new or changed since the last commit: name cases, or give --all".into());
        }
    } else if wanted != ["--all"] {
        if let Some(name) = wanted.iter().find(|name| !suite.cases.iter().any(|case| *name == case.id.as_str())) {
            return Err(format!("{} is not a GNU case of the suite", name.display()).into());
        }
        select(dir, &mut suite, |case| wanted.iter().any(|name| name == case.id.as_str()))?;
    }
    let oracle = if flag == Some("--linux") || coreutils {
        // Docker's filter of system calls admits personality(2) for only a few values and answers
        // the rest with EPERM, which the guest's kernel never does. setarch's cases run without
        // that filter, still with no capabilities.
        let container = Container::start(
            &linux_image()?,
            suite.binary != "setarch",
            suite.cases.iter().any(|case| case.env.contains_key("BTEST_INSTALLED")),
        )?;
        Oracle::linux(bu_case::renamed::original(&suite.binary), container.into())?
    } else {
        Oracle::new(&suite.binary, debian)?
    };
    let version = oracle.version()?;
    if version.contains("coreutils)")
        && dir
            .canonicalize()?
            .ancestors()
            .any(|p| p.join("COREUTILS-REFERENCE").is_file())
    {
        return Err("capture coreutils suites with --linux".into());
    }
    let support = Support::new(dir, &suite, &oracle, decoder)?;
    let golden = dir.join("golden");
    if !golden.exists() {
        fs::create_dir(&golden)?;
    }
    if !golden.symlink_metadata()?.is_dir() {
        return Err("expected a golden directory".into());
    }
    let mut staged = Vec::new();
    let mut stage = |name: String, bytes: &[u8]| -> Result<()> {
        let mut file = golden_file(&golden)?;
        file.write_all(bytes)?;
        staged.push((file, golden.join(name)));
        Ok(())
    };
    let mut networks = network::capture(dir, &suite, &oracle)?;
    let mut captured = HashMap::new();
    let mut batch = if debian
        && suite.binary == "diff"
        && std::env::var_os("BCAPTURE_DIFF_HISTORY").is_some()
    {
        let cases: Vec<_> = suite.cases.iter().collect();
        Some(revisions::capture(dir, &oracle, &cases)?.into_iter())
    } else {
        None
    };
    for case in &mut suite.cases {
        let id = &case.id;
        // Compression admits multiple encodings. Keep the workspace bytes
        // only after the reference has recovered the entire fixture.
        if cross::compressed_member(case, &suite.binary) {
            case.cross_decode = true;
        }
        let network = networks.goldens.remove(id);
        // network.rs has already replaced the changing fields of its captures.
        let fields = network.is_none();
        let result = if let Some(results) = &mut batch {
            results.next().ok_or("missing revision")?
        } else if let Some(result) = network {
            result
        } else {
            capture(dir, &oracle, case, support.as_ref()).map_err(|e| format!("{id}: {e}"))?
        };
        let archive = cross::archive_member(case, &suite.binary);
        if archive {
            // Preserve the reference bytes as the golden. Require both exact
            // encoding and independent recovery of the fixture contents.
            case.cross_decode = true;
            let ours = capture(dir, &oracle, case, support.as_ref())?;
            if ours.status != "0" || ours.out != result.out {
                return Err(format!(
                    "{id}: archive differs from reference at byte {:?}, status {}",
                    ours.out.iter().zip(&result.out).position(|(a, b)| a != b),
                    ours.status
                )
                .into());
            }
        }
        let provenance = if case.cross_decode {
            if result.status != "0" {
                return Err(format!("{id}: encoder failed with status {}", result.status).into());
            }
            support.as_ref().ok_or("missing cross decoder")?.verify(
                dir,
                case,
                &result.out,
                &suite.binary,
            )?
        } else {
            version.clone()
        };
        if let Some(bytes) = &result.tree {
            stage(format!("{id}.tree"), bytes)?;
        } else if !case.tree.is_empty() {
            return Err(format!("{id}: missing output tree").into());
        }
        let mut stdout = result.out;
        let mut stderr = result.err;
        if fields {
            stdout = tokens::replace(&suite.binary, id, stdout)?
        }
        if suite.binary == "strace" {
            stdout = tokens::trace(&stdout);
            stderr = tokens::trace(&stderr);
        }
        if matches!(&suite.binary[..], "ping" | "ping6" | "traceroute") {
            stdout = tokens::trips(&stdout);
            if id == "gateway" {
                // btest sends these to the gateway of its guest.
                stdout = tokens::gateway(stdout);
            }
        }
        if suite.binary == "ftp" && case.env.contains_key("BTEST_TIME") {
            stdout = tokens::speeds(&stdout);
        }
        if matches!(&suite.binary[..], "curl" | "wget") && case.env.contains_key("BTEST_TIME") {
            stdout = tokens::transfer(&stdout);
            stderr = tokens::transfer(&stderr);
            if suite.binary == "wget" {
                stdout = tokens::log(&stdout);
                stderr = tokens::log(&stderr);
            }
        }
        if suite.binary == "ldd" && id == "versions" {
            // Static inspection has no runtime load addresses. Preserve the
            // complete dependency list and version block, including paths.
            let mut report = Vec::new();
            for line in stdout.split_inclusive(|&b| b == b'\n') {
                if let Some((prefix, address)) = line.split_last_chunk::<22>() {
                    if address.starts_with(b" (0x")
                        && address[4..20].iter().all(u8::is_ascii_hexdigit)
                        && address.ends_with(b")\n")
                    {
                        report.extend_from_slice(prefix);
                        report.push(b'\n');
                        continue;
                    }
                }
                report.extend_from_slice(line);
            }
            stdout = report;
        }
        if case.env.contains_key("LOOPBACK_PEER") {
            for (key, address) in [
                ("{loopback}", std::net::Ipv4Addr::LOCALHOST),
                ("{wildcard}", std::net::Ipv4Addr::UNSPECIFIED),
            ] {
                let value = address.to_string();
                while let Some(i) = stdout
                    .windows(value.len())
                    .position(|s| s == value.as_bytes())
                {
                    stdout.splice(i..i + value.len(), key.bytes());
                }
            }
        }
        stage(format!("{id}.out"), &stdout)?;
        stage(format!("{id}.err"), &stderr)?;
        stage(
            format!("{id}.status"),
            format!("{}\n", result.status).as_bytes(),
        )?;
        captured.insert(id.clone(), format!("{id}\t{provenance}\n"));
    }
    let mut records = String::new();
    for id in &ids {
        if let Some(row) = captured.get(id) {
            records.push_str(row);
        } else if let Some(row) = recorded.get(id.as_str()) {
            records.push_str(row);
            records.push('\n');
        }
    }
    stage("ORACLE".into(), records.as_bytes())?;
    for (path, text) in networks.fixtures {
        let mut file = golden_file(&golden)?;
        file.write_all(text.as_bytes())?;
        staged.push((file, path));
    }
    for (file, path) in staged {
        file.persist(path)?;
    }
    let names: Vec<_> = suite.cases.iter().map(|case| case.id.as_str()).collect();
    if names.len() < total {
        println!("captured {} of {total} cases: {}", names.len(), names.join(", "));
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("bcapture: {error}");
        std::process::exit(1);
    }
}
