//! The account on the other computer, which ssh(1) and sftp(1) reach.
use super::{fatal, quoted, why, Exit, Options, Result};
use bu_ssh::{log, own};
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM},
};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
    time::Duration,
};

const USUAL: &[u8] = b".ssh/authorized_keys";
/// What the shell of the account runs, with the folder and the file as $1 and $2, and the keys on
/// its standard input. It begins a new line when the last one there has no end.
const ADD: &str = "cd && umask 077 && mkdir -p -- \"$1\" && \
{ if [ -s \"$2\" ] && [ -n \"$(tail -c 1 \"$2\")\" ]; then echo; fi && cat; } >>\"$2\" && \
{ if command -v restorecon >/dev/null 2>&1; then restorecon -F \"$1\" \"$2\"; fi; }";

/// What stands behind the name of a file for the folder that locks it, and how often to try for that.
const LOCK: &[u8] = b".lock";
/// A file that is not there yet begins under this name, in that folder.
const NEW: &[u8] = b"/new";
const TRIES: usize = 20;
/// These end the program, but not before it has cleaned up at both ends.
const ENDS: [i32; 3] = [SIGINT, SIGTERM, SIGHUP];

pub struct Remote<'a> {
    options: &'a Options,
    /// A folder of our own on this computer, once it is needed.
    folder: Option<PathBuf>,
    count: usize,
    /// The socket of the connection that sftp uses, while it runs.
    shared: Option<OsString>,
    /// The folder there that keeps others from the file, while it is ours.
    lock: Option<Vec<u8>>,
}
/// An error once a signal came that ends the program.
fn go_on() -> Result<()> {
    match ENDS.iter().any(|signal| caught(*signal) > 0) {
        true => Err(Exit),
        false => Ok(()),
    }
}
/// What ssh said about the key with this fingerprint: whether the server takes it, or nothing. Only
/// the last server counts, as others can be on the way to it.
fn taken(text: &str, mark: &str) -> Option<bool> {
    let last = text.rsplit("debug1: Authenticating to ").next()?;
    let said = |what: &str| {
        let mut lines = last.lines().filter_map(|line| line.strip_prefix(what));
        lines.any(|line| line.split(' ').any(|word| word == mark))
    };
    match said("debug1: Server accepts key: ") {
        true => Some(true),
        false => said("debug1: Offering public key: ").then_some(false),
    }
}
/// Whether ssh says this only because it was asked to say more.
fn is_noise(line: &str) -> bool {
    line.starts_with("debug1: ") || line.starts_with("OpenSSH_")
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
            lock: None,
        }
    }
    fn folder(&mut self) -> io::Result<&Path> {
        if self.folder.is_none() {
            let random: [u8; 8] = bu_cipher::random()?;
            let name = format!("ssh-copy-id.{:016x}", u64::from_le_bytes(random));
            let path = env::temp_dir().join(name);
            // From now on there is something to remove. The programs that run hear these too.
            for signal in ENDS {
                let _ = sigaction(signal, Some(&Sigaction::counted()), None);
            }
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
    /// Whether the server takes the key already. `mark` is its fingerprint: a login alone says
    /// nothing, because ssh also tries the keys that its configuration names.
    pub fn logs_in(&self, key: &Path, mark: &str) -> Result<bool> {
        // The agent can have another key that logs in before this one is offered. Without an agent
        // this one is the first, and the server says whether it takes it before anybody signs.
        for alone in [false, true] {
            let mut command = self.ssh();
            command.arg("-i").arg(key);
            // An open connection that is shared would let any key in.
            for option in [
                "ControlPath=none",
                "LogLevel=DEBUG",
                "FingerprintHash=sha256",
                "PreferredAuthentications=publickey",
                "IdentitiesOnly=yes",
            ] {
                command.args(["-o", option]);
            }
            if alone {
                command.args(["-o", "IdentityAgent=none", "-o", "BatchMode=yes"]);
            }
            self.there(&mut command);
            command
                .arg("exit")
                .stdout(Stdio::null())
                .stderr(Stdio::piped());
            let output = self.run(&mut command, None)?;
            go_on()?;
            let text = String::from_utf8_lossy(&output.stderr);
            let taken = taken(&text, mark);
            if alone || taken == Some(true) {
                return Ok(taken == Some(true));
            }
            // ssh has this status for its own errors, and else that of the command, which ran.
            let failed = output.status.code().is_none_or(|status| status == 255);
            if failed {
                let denied = ["Permission denied", "Too many authentication failures"];
                if denied.iter().any(|words| text.contains(words)) {
                    return Ok(false);
                }
                let lines = text.lines().filter(|line| !is_noise(line));
                let lines: Vec<_> = lines.map(log::shown).collect();
                return Err(fatal(&lines.join("\nERROR: ")));
            }
            if taken.is_some() {
                break;
            }
        }
        Ok(false)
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
            // Without that connection, there is no server of this name to look for.
            .args(["-o", "ProxyCommand=false"])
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
        // One connection for all steps, so that the password is asked once.
        let socket = ours.join("ssh").into_os_string();
        let mut command = self.ssh();
        command.args(["-f", "-N", "-M", "-S"]).arg(&socket);
        self.there(&mut command);
        self.shared = Some(socket);
        if !self.run(&mut command, None)?.status.success() {
            return Err(fatal("the keys were not added"));
        }
        let has = |output: &Output, name: &[u8]| {
            let mut lines = output.stdout.split(|byte| *byte == b'\n');
            lines.any(|line| {
                let end = line.strip_suffix(name);
                !line.starts_with(b"sftp> ")
                    && end.is_some_and(|start| start.is_empty() || start.ends_with(b"/"))
            })
        };
        let failed = |why: &str| {
            let shown = log::shown(&String::from_utf8_lossy(&target));
            fatal(&format!("{shown} {why}"))
        };
        let list = words(&[b"ls -1a \"", &folder, b"\"\n"]);
        // Nothing when the folder is not there, and also when it cannot be read.
        let look = |this: &Self| {
            let output = this.sftp(&list, false)?;
            Ok(Some(output).filter(|output| output.status.success() && has(output, b".")))
        };
        let unseen = "can be there, but its folder cannot be read";
        if look(self)?.is_none() {
            let folder = |what: &[u8]| words(&[what, b" \"", &folder, b"\"\n"]);
            if self.sftp(&folder(b"mkdir"), true)?.status.success() {
                if !self.sftp(&folder(b"chmod 700"), true)?.status.success() {
                    // sshd refuses a folder that others can write. The next run is not to find it.
                    self.sftp(&folder(b"rmdir"), false)?;
                    return Err(failed(
                        "was not made: its new folder did not take its rights",
                    ));
                }
            } else if look(self)?.is_none() {
                // Another one that runs now could have made it.
                return Err(failed(unseen));
            }
        }
        // Only one ssh-copy-id at a time reads the file and writes it: a server makes a folder for
        // one of them.
        let (lock, own) = ([&target[..], LOCK].concat(), [&name[..], LOCK].concat());
        let take = words(&[b"mkdir \"", &lock, b"\"\n"]);
        let (mut tries, mut free) = (0, 0);
        loop {
            go_on()?;
            if self.sftp(&take, false)?.status.success() {
                self.lock = Some(lock.clone());
                break;
            }
            if !look(self)?.is_some_and(|now| has(&now, &own)) {
                // The other one can have ended just now, but not each time.
                free += 1;
                if free == 5 {
                    return Err(failed("cannot be locked: its folder takes no new folder"));
                }
                continue;
            }
            tries += 1;
            if tries == TRIES {
                let lock = log::shown(&String::from_utf8_lossy(&lock));
                return Err(failed(&format!(
                    "is in use by another ssh-copy-id. If none runs, remove the folder {lock} there"
                )));
            }
            thread::sleep(Duration::from_secs(1));
        }
        // A file that is there and cannot be read whole stays as it is.
        let there = has(&look(self)?.ok_or_else(|| failed(unseen))?, &name);
        let mut all = Vec::new();
        if there {
            let get = words(&[b"get \"", &target, b"\" \"", &place, b"\"\n"]);
            if !self.sftp(&get, false)?.status.success() {
                return Err(failed("is there, and cannot be read"));
            }
            all = fs::read(&copy).map_err(|error| stuck(&error))?;
        }
        if all.last().is_some_and(|last| *last != b'\n') {
            all.push(b'\n');
        }
        all.extend(keys);
        go_on()?;
        fs::write(&copy, &all).map_err(|error| stuck(&error))?;
        // `reput` writes only what comes after the bytes that are there. So those stay, whatever
        // happens on the way, and the file keeps its rights, its owner, and its place behind a link.
        if there {
            let add = words(&[b"reput \"", &place, b"\" \"", &target, b"\"\n"]);
            if !self.sftp(&add, true)?.status.success() {
                return Err(fatal("the keys were not added"));
            }
        } else {
            let new = [&lock[..], NEW].concat();
            let put = words(&[b"put \"", &place, b"\" \"", &new, b"\"\nchmod 600 \"", &new]);
            if !self.sftp(&words(&[&put, b"\"\n"]), true)?.status.success() {
                return Err(fatal("the keys were not added"));
            }
            // `rename` replaces a file that another program made meanwhile, and `ln` never does.
            // The first name goes away with the lock.
            let name = words(&[b"ln \"", &new, b"\" \"", &target, b"\"\n"]);
            if !self.sftp(&name, true)?.status.success() {
                return Err(failed(
                    "was not made: it is there now, or the server has no hard links",
                ));
            }
        }
        // A program that knows nothing of the lock can have written at the same time.
        let after = ours.join("after");
        let place = after.as_os_str().as_bytes();
        let get = words(&[b"get \"", &target, b"\" \"", place, b"\"\n"]);
        if !self.sftp(&get, true)?.status.success() {
            return Err(failed(
                "cannot be read again, to see that the keys are there",
            ));
        }
        match fs::read(&after) {
            Ok(text) if text == all => Ok(()),
            _ => Err(failed(
                "was changed by another program at the same time. Look at it before you try again",
            )),
        }
    }
}
impl Drop for Remote<'_> {
    fn drop(&mut self) {
        if let Some(lock) = self.lock.take() {
            let remove = [b"-rm \"", &lock[..], NEW, b"\"\n-rmdir \"", &lock, b"\"\n"];
            let _ = self.sftp(&remove.concat(), false);
        }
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

#[test]
fn another_key_that_logs_in_says_nothing_about_this_one() {
    // What ssh of Debian 13 and ours write.
    let old = "debug1: Offering public key: /k/a b ED25519 SHA256:old explicit\n\
        debug1: Server accepts key: /k/a b ED25519 SHA256:old explicit\n\
        Authenticated to web ([192.0.2.1]:22) using \"publickey\".\n";
    let new = "debug1: Offering public key: new ED25519 SHA256:new explicit\n";
    let begin = "debug1: Authenticating to web:22 as 'una'\n";
    let yes = "debug1: Server accepts key: new ED25519 SHA256:new explicit\n";
    let said = |parts: &[&str]| taken(&parts.concat(), "SHA256:new");
    assert_eq!(said(&[begin, new, old]), Some(false));
    assert_eq!(said(&[begin, old]), None);
    assert_eq!(said(&[begin, new, yes]), Some(true));
    // The computer on the way takes it, and the last one does not.
    assert_eq!(said(&[begin, new, yes, begin, new, old]), Some(false));
}
