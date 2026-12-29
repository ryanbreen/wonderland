//! One container for each run of bcapture. A case runs inside it with what a new container would give it: its own
//! mount, process, IPC, host name, network, and control group namespaces, a new `/tmp`, `/work`, and `/dev`, a read-only
//! root, at most 16 processes, no capability but the ones it asks for, and Docker's filter of system calls. The scripts
//! `cases.sh` and `case.sh` do that in the container.
use crate::Result;
use bu_case::MAX_OUTPUT;
use std::cell::RefCell;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};
use tempfile::{tempdir, tempdir_in, TempDir};

/// What every container has, and nothing else: no network, no capability, and a read-only root. Only with `set_id` do
/// the set-user-ID and set-group-ID bits of programs count.
pub(crate) fn docker_run(processes: u32, set_id: bool) -> Command {
    let mut cmd = Command::new("docker");
    cmd.args(["run", "--rm", "-i", "--network=none", "--read-only", "--cap-drop=ALL"])
        .arg(format!("--pids-limit={processes}"));
    if !set_id {
        cmd.arg("--security-opt=no-new-privileges");
    }
    cmd
}

/// What makes the namespaces, and then what the cases of some commands ask for. A case holds only the latter, and only
/// when it asks.
const CAPABILITIES: [&str; 12] = [
    "CHOWN",
    "SYS_ADMIN",
    "NET_ADMIN",
    "MKNOD",
    "SETPCAP",
    "SETUID",
    "SETGID",
    "SETFCAP",
    "SYS_CHROOT",
    "SYS_PACCT",
    "NET_RAW",
    "AUDIT_WRITE",
];

pub(crate) struct Container {
    pub image: String,
    /// Where a case's directory is made. The container's `/mnt` is `mnt` in it.
    root: PathBuf,
    child: Child,
    cases: Option<ChildStdin>,
    answers: RefCell<BufReader<ChildStdout>>,
    _directory: TempDir,
}

impl Container {
    /// `confined` is false for a command whose cases need the system calls that Docker's filter refuses. With `set_id`,
    /// a case can ask for a program whose set-user-ID bit counts.
    pub(crate) fn start(image: &str, confined: bool, set_id: bool) -> Result<Self> {
        let directory = tempdir()?;
        // The path of a bind mount must not pass through a symbolic link.
        let root = directory.path().canonicalize()?;
        let share = root.join("mnt");
        fs::create_dir(&share)?;
        fs::write(share.join("cases.sh"), include_bytes!("cases.sh"))?;
        fs::write(share.join("case.sh"), include_bytes!("case.sh"))?;
        let mut cmd = docker_run(64, set_id);
        if confined {
            fs::write(share.join("filter"), filter(&[]))?;
        } else {
            cmd.arg("--security-opt=seccomp=unconfined");
        }
        let mut child = cmd
            .args(CAPABILITIES.map(|c| format!("--cap-add={c}")))
            .arg("--mount")
            .arg(format!("type=bind,src={},dst=/mnt", share.display()))
            .args([image, "/bin/sh", "/mnt/cases.sh"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        Ok(Self {
            image: image.into(),
            root,
            cases: child.stdin.take(),
            answers: RefCell::new(BufReader::new(child.stdout.take().unwrap())),
            child,
            _directory: directory,
        })
    }

    /// A directory for one case. The container sees it when the case runs, not before: Docker Desktop looks at each new
    /// file in a mounted directory, and for about a second the container then reads one that was still empty as empty.
    pub(crate) fn directory(&self) -> Result<TempDir> {
        Ok(tempdir_in(&self.root)?)
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        // The container ends with its standard input, and Docker then removes it.
        self.cases = None;
        let _ = self.child.wait();
    }
}

/// One command in the container, with what it has beside the namespaces.
#[derive(Default)]
pub(crate) struct Cell {
    /// fstab(5) lines, in order.
    mounts: String,
    /// More of them, for when the rest is done, because they can hide the kernel's /proc.
    late: String,
    capabilities: Vec<&'static str>,
    pub hostname: &'static str,
    /// Run as user and group 65534.
    pub nobody: bool,
    /// The set-user-ID and set-group-ID bits of programs count.
    pub set_id: bool,
    /// Have the first loop device, which only root may open.
    pub loop_device: bool,
    words: Vec<String>,
}

impl Cell {
    /// `/tmp`, and `/work` where the command starts, which can hold programs only if `exec`.
    pub(crate) fn new(exec: bool) -> Self {
        let mut cell = Self::default();
        cell.tmpfs("/tmp", "mode=1777");
        cell.tmpfs("/work", if exec { "mode=755,size=64m,exec" } else { "mode=755,size=64m" });
        cell
    }

    pub(crate) fn tmpfs(&mut self, target: &str, options: &str) {
        writeln!(
            self.mounts,
            "tmpfs {target} tmpfs nosuid,nodev,noexec,relatime,X-mount.mkdir,{options}"
        )
        .unwrap();
    }

    /// Show a file or a directory at `target`. One from outside the container's own directory is copied there once.
    pub(crate) fn mount(&mut self, container: &Container, from: &Path, target: &str, options: &str) -> Result<()> {
        let name = match from.strip_prefix(&container.root) {
            Ok(name) => name.to_owned(),
            Err(_) => {
                let name = Path::new("drivers").join(target.trim_start_matches('/').replace('/', "-"));
                let share = container.root.join("mnt");
                let copy = share.join(&name);
                if !copy.exists() {
                    fs::create_dir_all(share.join("drivers"))?;
                    fs::copy(from, copy).map_err(|e| format!("{}: {e}", from.display()))?;
                }
                name
            }
        };
        writeln!(self.mounts, "/mnt/{} {target} none bind,{options}", name.display())?;
        Ok(())
    }

    /// Show a file or a directory of the fixture at the same place below the root.
    pub(crate) fn mount_fixture(&mut self, name: &str, options: &str) {
        writeln!(self.late, "/fixture/{name} /{name} none bind,{options}").unwrap();
    }

    pub(crate) fn capabilities(&mut self, names: &[&'static str]) {
        self.capabilities.extend(names);
    }

    pub(crate) fn arg(&mut self, word: impl Into<String>) -> &mut Self {
        self.words.push(word.into());
        self
    }

    pub(crate) fn args<T: Into<String>>(&mut self, words: impl IntoIterator<Item = T>) -> &mut Self {
        self.words.extend(words.into_iter().map(Into::into));
        self
    }

    /// Run it in `at`, a directory that the container made, and keep so many bytes of standard output. `timeout` is
    /// the command's own limit, or what it may take if it has none.
    pub(crate) fn run(
        &self,
        container: &Container,
        at: &Path,
        input: Option<File>,
        keep: usize,
        timeout: Duration,
    ) -> Result<Output> {
        fs::write(at.join("fstab"), &self.mounts)?;
        fs::write(at.join("late"), &self.late)?;
        let mut file = File::create(at.join("input"))?;
        if let Some(mut input) = input {
            io::copy(&mut input, &mut file)?;
        }
        drop(file);
        let (ids, home) = if self.nobody {
            ("--reuid=65534 --regid=65534 --groups=65534", "/nonexistent")
        } else {
            ("", "/root")
        };
        let mut caps = "-all".to_owned();
        for name in &self.capabilities {
            write!(caps, ",+{}", name.to_lowercase())?;
        }
        fs::write(at.join("filter"), filter(&self.capabilities))?;
        let host = self.hostname;
        let bits = if self.set_id { "" } else { "--no-new-privs" };
        let node = if self.loop_device { "loop0" } else { "" };
        let mut script = format!("ids='{ids}' caps={caps} home={home} host={host} bits={bits} loop={node}\nset --");
        for word in &self.words {
            write!(script, " '{}'", word.replace('\'', r"'\''"))?;
        }
        fs::write(at.join("case"), script + "\n")?;
        let name = at.file_name().ok_or("invalid case directory")?;
        let shown = container.root.join("mnt").join(name);
        fs::rename(at, &shown)?;
        let name = name.display();
        // The command's own limit comes first. This one is for what runs before it.
        let limit = timeout + Duration::from_secs(30);
        let start = Instant::now();
        let line = format!("{name} {} {keep} {}\n", limit.as_secs_f64(), MAX_OUTPUT + 1);
        let mut answer = String::new();
        if container.cases.as_ref().unwrap().write_all(line.as_bytes()).is_err()
            || container.answers.borrow_mut().read_line(&mut answer)? == 0
        {
            return Err("the container ended before the case did".into());
        }
        if !answer.trim().is_empty() {
            return Err(format!("the container could not copy: {}", answer.trim()).into());
        }
        let elapsed = start.elapsed();
        fs::rename(shown, at)?;
        let stderr = fs::read(at.join("err"))?;
        let code: i32 = fs::read_to_string(at.join("status"))
            .map_err(|_| format!("the case did not start: {}", String::from_utf8_lossy(&stderr)))?
            .trim()
            .parse()?;
        if code == 137 && elapsed >= timeout {
            return Err(format!("still running after {} s, so it was killed", elapsed.as_secs()).into());
        }
        Ok(Output {
            status: ExitStatus::from_raw(code << 8),
            stdout: fs::read(at.join("out"))?,
            stderr,
        })
    }
}

/// The system calls, by their numbers for arm64 and x86-64, that Docker's filter admits because the container may
/// administer. Without these a case could make a user namespace or read the kernel's log. They were found by asking
/// for every call in containers with and without the capability.
const ADMINISTRATION: [(u32, u32); 14] = [
    (18, 212),  // lookup_dcookie
    (39, 166),  // umount2
    (40, 165),  // mount
    (60, 179),  // quotactl
    (97, 272),  // unshare
    (116, 103), // syslog
    (241, 298), // perf_event_open
    (262, 300), // fanotify_init
    (268, 308), // setns
    (280, 321), // bpf
    (428, 428), // open_tree
    (431, 431), // fsconfig
    (442, 442), // mount_setattr
    (443, 443), // quotactl_fd
];

/// A classic BPF program (seccomp(2)) that refuses what Docker's filter refuses in a container that has only these
/// capabilities.
fn filter(capabilities: &[&str]) -> Vec<u8> {
    const LOAD: u16 = 0x20;
    const EQUAL: u16 = 0x15;
    const ANY_BIT: u16 = 0x45;
    const RETURN: u16 = 0x06;
    const ALLOW: u32 = 0x7fff_0000;
    const ERROR: u32 = 0x0005_0000;
    let mut code: Vec<(u16, u8, u8, u32)> = Vec::new();
    // seccomp_data has the call's number at 0, the architecture at 4, and the first argument at 16.
    for (architecture, column) in [(0xc000_00b7, 0), (0xc000_003e, 1)] {
        let number = |pair: (u32, u32)| [pair.0, pair.1][column];
        let mut rules = vec![(LOAD, 0, 0, 0)];
        let mut refuse = |call: u32, error: u32| {
            rules.extend([(EQUAL, 0, 1, call), (RETURN, 0, 0, ERROR | error)]);
        };
        if !capabilities.contains(&"SYS_CHROOT") {
            refuse(number((51, 161)), 1);
        }
        if !capabilities.contains(&"SYS_ADMIN") {
            for call in ADMINISTRATION {
                refuse(number(call), 1);
            }
            // clone3(2) answers that it does not exist, so that the C library uses clone(2), which must not make a namespace.
            refuse(435, 38);
            rules.extend([
                (EQUAL, 0, 3, number((220, 56))),
                (LOAD, 0, 0, 16),
                (ANY_BIT, 0, 1, 0x7e02_0000),
                (RETURN, 0, 0, ERROR | 1),
            ]);
        }
        rules.push((RETURN, 0, 0, ALLOW));
        code.push((LOAD, 0, 0, 4));
        code.push((EQUAL, 0, rules.len() as u8, architecture));
        code.extend(rules);
    }
    // No other architecture runs the reference images.
    code.push((RETURN, 0, 0, 0x8000_0000));
    code.iter()
        .flat_map(|&(op, yes, no, value)| {
            let [a, b] = op.to_ne_bytes();
            let [c, d, e, f] = value.to_ne_bytes();
            [a, b, yes, no, c, d, e, f]
        })
        .collect()
}
