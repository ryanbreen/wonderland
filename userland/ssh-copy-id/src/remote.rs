//! The account on the other computer, which ssh(1) and sftp(1) reach.
use super::{fatal, quoted, why, Exit, Options, Result};
use bu_ssh::{log, own};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const USUAL: &[u8] = b".ssh/authorized_keys";
/// What the shell of the account runs, with the folder and the file as $1 and $2, and the keys on
/// its standard input. It begins a new line when the last one there has no end.
const ADD: &str = "cd && umask 077 && mkdir -p -- \"$1\" && \
{ if [ -s \"$2\" ] && [ -n \"$(tail -c 1 \"$2\")\" ]; then echo; fi && cat; } >>\"$2\" && \
{ if command -v restorecon >/dev/null 2>&1; then restorecon -F \"$1\" \"$2\"; fi; }";

pub struct Remote<'a> {
    options: &'a Options,
    /// A folder of our own on this computer, once it is needed.
    folder: Option<PathBuf>,
    count: usize,
    /// The socket of the connection that sftp uses, while it runs.
    shared: Option<OsString>,
}
fn stuck(error: &io::Error) -> Exit {
    fatal(&why(error))
}
/// The folder and the name of a file there.
fn parts(target: &[u8]) -> (&[u8], &[u8]) {
    match target.iter().rposition(|byte| *byte == b'/') {
        Some(0) => (b"/", &target[1..]),
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (b".", target),
    }
}

impl<'a> Remote<'a> {
    pub fn new(options: &'a Options) -> Self {
        Self {
            options,
            folder: None,
            count: 0,
            shared: None,
        }
    }
    fn folder(&mut self) -> io::Result<&Path> {
        if self.folder.is_none() {
            let random: [u8; 8] = bu_cipher::random()?;
            let name = format!("ssh-copy-id.{:016x}", u64::from_le_bytes(random));
            let path = env::temp_dir().join(name);
            fs::DirBuilder::new().mode(0o700).create(&path)?;
            self.folder = Some(path);
        }
        Ok(self.folder.as_deref().unwrap_or(Path::new("")))
    }
    /// A file with this public key, which ssh takes for one whose private half the agent has.
    pub fn public(&mut self, line: &[u8]) -> io::Result<PathBuf> {
        self.count += 1;
        let name = format!("key{}.pub", self.count);
        let path = self.folder()?.join(&name);
        own::create(&path, line, 0o600)?;
        Ok(path)
    }
    fn run(&self, command: &mut Command, input: Option<&[u8]>) -> Result<Output> {
        let name = command.get_program().to_owned();
        if self.options.trace {
            let mut line = b"+ ".to_vec();
            line.extend(name.as_bytes());
            for word in command.get_args() {
                line.push(b' ');
                line.extend(quoted(word.as_bytes()));
            }
            log::plain(&log::shown(&String::from_utf8_lossy(&line)));
        }
        command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        let mut run = || {
            let mut child = command.spawn()?;
            if let (Some(mut pipe), Some(input)) = (child.stdin.take(), input) {
                // The status says it when the program ended early.
                let _ = pipe.write_all(input);
            }
            child.wait_with_output()
        };
        run().map_err(|error| fatal(&format!("{}: {}", name.display(), why(&error))))
    }
    fn ssh(&self) -> Command {
        let mut command = Command::new("ssh");
        command.args(["-a", "-x"]);
        command
    }
    /// With -p, -o, and -F, and the host after them.
    fn there(&self, command: &mut Command) {
        for (letter, value) in &self.options.passed {
            command.arg(format!("-{}", char::from(*letter))).arg(value);
        }
        command.arg(&self.options.host);
    }
    /// Whether the key opens the account already.
    pub fn logs_in(&self, key: &Path) -> Result<bool> {
        let mut command = self.ssh();
        command.arg("-i").arg(key);
        // An open connection that is shared would let any key in.
        for option in [
            "ControlPath=none",
            "LogLevel=INFO",
            "PreferredAuthentications=publickey",
            "IdentitiesOnly=yes",
        ] {
            command.args(["-o", option]);
        }
        self.there(&mut command);
        command
            .arg("exit")
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let output = self.run(&mut command, None)?;
        // ssh has this status for its own errors, and else that of the command, which ran.
        if output.status.code() != Some(255) {
            return Ok(true);
        }
        let text = String::from_utf8_lossy(&output.stderr);
        let denied = ["Permission denied", "Too many authentication failures"];
        if denied.iter().any(|words| text.contains(words)) {
            return Ok(false);
        }
        let lines: Vec<_> = text.lines().map(log::shown).collect();
        Err(fatal(&lines.join("\nERROR: ")))
    }
    fn target(&self) -> &[u8] {
        self.options.target.as_deref().unwrap_or(USUAL)
    }
    pub fn add(&self, keys: &[u8]) -> Result<()> {
        let (folder, _) = parts(self.target());
        let mut command = self.ssh();
        self.there(&mut command);
        let mut words = b"exec sh -c ".to_vec();
        for word in [ADD.as_bytes(), b"sh", folder, self.target()] {
            words.extend(quoted(word));
            words.push(b' ');
        }
        words.pop();
        let output = self.run(command.arg(OsStr::from_bytes(&words)), Some(keys))?;
        if output.status.success() {
            Ok(())
        } else {
            // ssh and the shell there said why.
            Err(fatal("the keys were not added"))
        }
    }
    fn sftp(&self, batch: &[u8], shown: bool) -> Result<Output> {
        let mut command = Command::new("sftp");
        let path = self.shared.as_deref().unwrap_or_default();
        let mut option = OsString::from("ControlPath=");
        option.push(path);
        command
            .args(["-q", "-b", "-", "-o"])
            .arg(option)
            .arg("shared");
        command.stdout(Stdio::piped());
        if !shown {
            command.stderr(Stdio::null());
        }
        self.run(&mut command, Some(batch))
    }
    pub fn add_with_sftp(&mut self, keys: &[u8]) -> Result<()> {
        // sftp would look for names that fit a pattern.
        let special = |byte: &u8| b"*?[]\\\"\n".contains(byte);
        if self.target().iter().any(special) {
            return Err(fatal(
                "-s cannot use a path with one of the characters *?[]\\\"",
            ));
        }
        let (folder, name) = parts(self.target());
        let words = |parts: &[&[u8]]| parts.concat();
        let (folder, name) = (folder.to_vec(), name.to_vec());
        let target = self.target().to_vec();
        let ours = self.folder().map_err(|error| stuck(&error))?.to_owned();
        let copy = ours.join("keys");
        let place = copy.as_os_str().as_bytes().to_vec();
        if place.iter().any(special) {
            return Err(fatal(
                "TMPDIR has a character that sftp cannot take in a name",
            ));
        }
        // One connection for both steps, so that the password is asked once.
        let socket = ours.join("ssh").into_os_string();
        let mut command = self.ssh();
        command.args(["-f", "-N", "-M", "-S"]).arg(&socket);
        self.there(&mut command);
        if !self.run(&mut command, None)?.status.success() {
            return Err(fatal("the keys were not added"));
        }
        self.shared = Some(socket);
        // What is there now. The list tells a file that cannot be read from one that is not there:
        // to write a new one in its place would take away the keys that it has.
        let batch = words(&[
            b"-ls -1a \"",
            &folder,
            b"\"\n-get \"",
            &target,
            b"\" \"",
            &place,
            b"\"\n",
        ]);
        let output = self.sftp(&batch, false)?;
        if !output.status.success() {
            return Err(fatal("sftp did not work there"));
        }
        let listed = |name: &[u8]| {
            let mut lines = output.stdout.split(|byte| *byte == b'\n');
            lines.any(|line| {
                let end = line.strip_suffix(name);
                !line.starts_with(b"sftp> ")
                    && end.is_some_and(|start| start.is_empty() || start.ends_with(b"/"))
            })
        };
        let mut all = match fs::read(&copy) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound && !listed(&name) => Vec::new(),
            Err(_) => {
                let shown = log::shown(&String::from_utf8_lossy(&target));
                return Err(fatal(&format!("{shown} is there, and cannot be read")));
            }
        };
        let is_new = all.is_empty();
        if all.last().is_some_and(|last| *last != b'\n') {
            all.push(b'\n');
        }
        all.extend(keys);
        fs::write(&copy, &all).map_err(|error| stuck(&error))?;
        let mut batch = Vec::new();
        if !listed(b".") {
            batch = words(&[b"mkdir \"", &folder, b"\"\nchmod 700 \"", &folder, b"\"\n"]);
        }
        batch.extend(words(&[b"put \"", &place, b"\" \"", &target, b"\"\n"]));
        if is_new {
            batch.extend(words(&[b"chmod 600 \"", &target, b"\"\n"]));
        }
        if self.sftp(&batch, true)?.status.success() {
            Ok(())
        } else {
            Err(fatal("the keys were not added"))
        }
    }
}
impl Drop for Remote<'_> {
    fn drop(&mut self) {
        if let Some(socket) = self.shared.take() {
            let mut command = self.ssh();
            command.arg("-S").arg(socket).args(["-O", "exit", "shared"]);
            command.stderr(Stdio::null());
            let _ = self.run(&mut command, None);
        }
        if let Some(folder) = self.folder.take() {
            let _ = fs::remove_dir_all(folder);
        }
    }
}

#[test]
fn the_other_shell_adds_the_keys_after_what_is_there() {
    use std::os::unix::fs::PermissionsExt;
    let random: [u8; 8] = bu_cipher::random().unwrap();
    let home = env::temp_dir().join(format!("copy-id-{:x}", u64::from_le_bytes(random)));
    fs::create_dir(&home).unwrap();
    let add = |keys: &[u8]| {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", ADD, "sh", "a b", "a b/keys"]);
        let mut child = command
            .env("HOME", &home)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(keys).unwrap();
        assert!(child.wait().unwrap().success());
    };
    let (folder, file) = (home.join("a b"), home.join("a b/keys"));
    add(b"one\n");
    let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&file)), (0o700, 0o600));
    add(b"two\n");
    fs::write(&file, b"one\ntwo").unwrap();
    add(b"three\n");
    let text = fs::read(&file).unwrap();
    fs::remove_dir_all(&home).unwrap();
    assert_eq!(text, b"one\ntwo\nthree\n");
}
