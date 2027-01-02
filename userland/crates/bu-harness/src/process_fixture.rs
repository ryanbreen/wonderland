use bu_case::Case;
use std::{
    fs,
    io::{self, Read, Seek, Write},
    os::{
        fd::OwnedFd,
        unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
};

pub fn worker() -> io::Result<()> {
    io::stdout().write_all(b"+")?;
    io::stdout().flush()?;
    io::copy(&mut io::stdin(), &mut io::sink())?;
    Ok(())
}

/// The name of a worker's copy of the runner, which is no file of the suite.
fn image_name(role: char) -> String {
    format!("bt{:x}{role}", std::process::id())
}
/// Whether this file of a case is the copy of the runner that a worker of this process runs.
pub fn is_image(scratch: &Path, file: &Path) -> bool {
    file.parent() == Some(scratch)
        && ['a', 'b', 'h']
            .iter()
            .any(|&role| file.file_name() == Some(image_name(role).as_ref()))
}

struct Worker {
    child: Child,
    name: String,
    executable: std::path::PathBuf,
}
impl Worker {
    /// `group` is the process group that it joins on macOS, or 0 for one of its own.
    fn start(
        scratch: &Path,
        role: char,
        image: &mut fs::File,
        stderr: Stdio,
        group: u32,
    ) -> io::Result<Self> {
        let parent = std::process::id();
        let name = image_name(role);
        let path = scratch.join(&name);
        {
            let mut dest = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o700)
                .open(&path)?;
            image.rewind()?;
            io::copy(image, &mut dest)?;
        }
        let mut command = Command::new(&path);
        // Its sandbox lets a case signal its own process group alone, which has the workers.
        #[cfg(target_os = "macos")]
        std::os::unix::process::CommandExt::process_group(&mut command, group as i32);
        #[cfg(not(target_os = "macos"))]
        let _ = group;
        let child = command
            .arg("__fixture")
            .current_dir("/")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(stderr)
            .spawn()?;
        let mut worker = Self {
            child,
            name,
            executable: path,
        };
        let mut ready = [0];
        worker.child.stdout.take().unwrap().read_exact(&mut ready)?;
        let stat = bu_proc::Proc::new("/").stat(worker.child.id())?;
        if ready != [b'+']
            || stat.pid != worker.child.id()
            || stat.ppid != parent
            || stat.comm != worker.name.as_bytes()
        {
            return Err(io::Error::other("fixture identity mismatch"));
        }
        Ok(worker)
    }
    fn finish(&mut self, expected: Option<i32>) -> io::Result<()> {
        if self.child.stdin.is_some() && expected.is_none() && self.child.try_wait()?.is_some() {
            return Err(io::Error::other("worker exited before release"));
        }
        drop(self.child.stdin.take());
        let status = self.child.wait()?;
        if status.signal() != expected || (expected.is_none() && !status.success()) {
            return Err(io::Error::other(format!(
                "fixture {}: expected {expected:?}, got {status}",
                self.name
            )));
        }
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// A worker that holds a socket as its standard error, which it never writes.
pub struct Holder(Worker);
impl Holder {
    pub fn start(dir: &Path, mut image: fs::File, socket: OwnedFd) -> io::Result<Self> {
        Worker::start(dir, 'h', &mut image, socket.into(), 0).map(Self)
    }
    pub fn finish(mut self) -> io::Result<()> {
        self.0.finish(None)
    }
}

pub struct Tree {
    first: Worker,
    peer: Worker,
    expected: Option<i32>,
    release: Option<(bool, Vec<u8>)>,
}
impl Tree {
    pub fn start(case: &Case, dir: &Path, mut image: fs::File) -> io::Result<Self> {
        let mode = case
            .env
            .get("BTEST_PROCESS")
            .ok_or_else(|| io::Error::other("missing process mode"))?;
        let exit_peer = match mode.as_encoded_bytes() {
            b"exit" => Some(false),
            b"exit-peer" => Some(true),
            _ => None,
        };
        let release = match (exit_peer, case.env.get("BTEST_EXIT_ON")) {
            (Some(peer), Some(line))
                if line
                    .as_encoded_bytes()
                    .strip_suffix(b"\n")
                    .is_some_and(|s| !s.contains(&b'\n')) =>
            {
                Some((peer, line.as_encoded_bytes().to_vec()))
            }
            (None, None) => None,
            _ => {
                return Err(io::Error::other(
                    "expected a single stdout line for worker exit",
                ))
            }
        };
        let expected = if mode == "alive" || release.is_some() {
            None
        } else {
            Some(
                mode.to_str()
                    .and_then(|v| v.parse().ok())
                    .filter(|n| (1..=64).contains(n))
                    .ok_or_else(|| io::Error::other("invalid fixture signal"))?,
            )
        };
        // A file that the first worker alone has open for writing, as its standard error,
        // which it never writes. Others can look at the case's files, but only to read.
        let held = format!("bt{:x}a.held", std::process::id());
        let stderr = match case.argv.iter().any(|arg| arg == "{name}.held") {
            true => fs::File::create_new(dir.join(held))?.into(),
            false => Stdio::inherit(),
        };
        let first = Worker::start(dir, 'a', &mut image, stderr, 0)?;
        let group = first.child.id();
        let tree = Self {
            peer: Worker::start(dir, 'b', &mut image, Stdio::inherit(), group)?,
            first,
            expected,
            release,
        };
        if case
            .argv
            .iter()
            .any(|arg| arg == "{name}" || arg == "^{name}$")
        {
            let matches =
                bu_proc::Proc::new("/").select(|row| row.comm == tree.first.name.as_bytes())?;
            if matches.len() != 1 || matches[0].pid != tree.first.child.id() {
                return Err(io::Error::other("worker name is not unique"));
            }
        }
        Ok(tree)
    }
    /// The process group of the workers, on macOS.
    pub fn group(&self) -> u32 {
        self.first.child.id()
    }
    // pidwait -c writes the match count after selection. Only then can
    // the specified worker exit without racing the process table scan.
    // A signal case may itself be waiting for us to reap (killall -w).
    pub fn observe(&mut self, stdout: &[u8]) -> io::Result<()> {
        if let Some((peer, line)) = &self.release {
            if stdout.starts_with(line) {
                let worker = if *peer {
                    &mut self.peer
                } else {
                    &mut self.first
                };
                if worker.child.try_wait()?.is_some() {
                    return Err(io::Error::other("worker exited before selection"));
                }
                drop(worker.child.stdin.take());
                self.release = None;
            }
        }
        if self.expected.is_some() || self.first.child.stdin.is_none() {
            self.first.child.try_wait()?;
        }
        if self.peer.child.stdin.is_none() {
            self.peer.child.try_wait()?;
        }
        Ok(())
    }

    pub fn expand(&self, data: &[u8]) -> Vec<u8> {
        let mut result = data.to_vec();
        for (key, value) in [
            ("{uid}", bu_sys::user_ids().1.to_string()),
            ("{pid}", self.first.child.id().to_string()),
            ("{name}", self.first.name.clone()),
            ("{peer_pid}", self.peer.child.id().to_string()),
            ("{peer}", self.peer.name.clone()),
            ("{parent}", std::process::id().to_string()),
        ] {
            let mut pos = 0;
            while let Some(i) = result[pos..]
                .windows(key.len())
                .position(|w| w == key.as_bytes())
            {
                pos += i;
                result.splice(pos..pos + key.len(), value.bytes());
                pos += value.len();
            }
        }
        // The fixture argv[0] comes from the launch, independently of procfs.
        let key = b"{fixture_exe}";
        if let Some(i) = result.windows(key.len()).position(|w| w == key) {
            result.splice(
                i..i + key.len(),
                self.first
                    .executable
                    .as_os_str()
                    .as_encoded_bytes()
                    .iter()
                    .copied(),
            );
        }
        result
    }
    pub fn check_nice(&self, expected: i32) -> io::Result<()> {
        use bu_sys::process::{getpriority, Scope};
        let actual = getpriority(Scope::Process, self.first.child.id())?;
        let peer = getpriority(Scope::Process, self.peer.child.id())?;
        if actual != expected || peer == expected {
            return Err(io::Error::other(format!(
                "expected nice {expected} on selected worker only, got {actual} and {peer}"
            )));
        }
        Ok(())
    }
    pub fn finish(mut self) -> io::Result<()> {
        if self.release.is_some() {
            return Err(io::Error::other("missing process exit cue"));
        }
        self.first.finish(self.expected)?;
        self.peer.finish(None)
    }
}
