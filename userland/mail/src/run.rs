//! The user's shell, editor, and pager.
use crate::settings::Settings;
use bu_sys::OpenFlags;
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{fs::OpenOptionsExt, process::ExitStatusExt},
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
};

/// Let the user's shell run a command.
pub fn shell(settings: &Settings, command: &[u8]) -> Command {
    let shell = settings.either("SHELL").unwrap_or_else(|| b"/bin/sh".to_vec());
    let mut run = Command::new(bu_sys::os_str(&shell));
    run.arg("-c").arg(bu_sys::os_str(command));
    run
}
/// Give a command this text, and take what it writes if `out` is a pipe. A command that does
/// not read all of it is no error.
pub fn filter(settings: &Settings, command: &[u8], text: &[u8], out: Stdio) -> io::Result<(ExitStatus, Vec<u8>)> {
    let mut child = shell(settings, command).stdin(Stdio::piped()).stdout(out).spawn()?;
    let mut answer = Vec::new();
    std::thread::scope(|scope| {
        if let Some(mut input) = child.stdin.take() {
            scope.spawn(move || input.write_all(text));
        }
        child.stdout.take().map_or(Ok(0), |mut out| out.read_to_end(&mut answer))
    })?;
    Ok((child.wait()?, answer))
}
/// How a command ended, if it was no success.
pub fn end(status: ExitStatus) -> String {
    match (status.code(), status.signal()) {
        (Some(code), _) => format!("Fatal error, process exited with code {code}."),
        (_, number) => format!("Fatal error, process ended by signal {}.", number.unwrap_or_default()),
    }
}

/// A file for an editor, which nobody else can read.
struct Scratch(PathBuf);
impl Scratch {
    fn new(text: &[u8]) -> io::Result<Self> {
        let folder = std::env::var_os("TMPDIR").filter(|path| !path.is_empty());
        let folder = PathBuf::from(folder.unwrap_or_else(|| "/tmp".into()));
        loop {
            let mut random = [0; 8];
            let got = bu_sys::random_bytes(&mut random)?;
            if got != random.len() {
                continue;
            }
            let path = folder.join(format!("mail.{:016x}", u64::from_ne_bytes(random)));
            let flags = OpenFlags::NOFOLLOW as i32;
            match OpenOptions::new().write(true).create_new(true).mode(0o600).custom_flags(flags).open(&path) {
                Ok(mut file) => {
                    let scratch = Self(path);
                    file.write_all(text)?;
                    return Ok(scratch);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
        }
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
pub fn editor(settings: &Settings, is_visual: bool) -> Vec<u8> {
    let (name, usual) = if is_visual { ("VISUAL", "vi") } else { ("EDITOR", "ex") };
    settings.either(name).unwrap_or_else(|| usual.into())
}
/// What is wrong with a text that an editor left.
pub type Check<'a> = &'a dyn Fn(&[u8]) -> Result<(), &'static str>;
/// Let the user change a text, and return it if something changed. What was written and cannot be
/// used stays in its file.
pub fn edit(editor: &[u8], text: &[u8], check: Check) -> io::Result<Option<Vec<u8>>> {
    let scratch = Scratch::new(text)?;
    // The value can have arguments, so the shell reads it. The name comes as an argument.
    let command = [editor, b" \"$@\""].concat();
    let status = Command::new("/bin/sh").args([OsStr::new("-c"), bu_sys::os_str(&command), OsStr::new("mail")]).arg(&scratch.0).status()?;
    let mut now = Vec::new();
    // An editor can put a new file there.
    let read = File::open(&scratch.0).and_then(|mut file| file.read_to_end(&mut now));
    let trouble = match (status.success(), read) {
        (false, _) => end(status),
        (_, Err(e)) => return Err(e),
        _ if now == text => return Ok(None),
        _ => match check(&now) {
            Ok(()) => return Ok(Some(now)),
            Err(what) => format!("{what}."),
        },
    };
    if now.is_empty() || now == text {
        return Err(io::Error::other(trouble));
    }
    let kept = scratch.0.clone();
    std::mem::forget(scratch);
    Err(io::Error::other(format!("{trouble} What you wrote is in {}", kept.display())))
}
/// Show a long text page by page.
pub fn page(settings: &Settings, text: &[u8]) -> io::Result<()> {
    let pager = settings.either("PAGER").unwrap_or_else(|| b"more".to_vec());
    let mut child = Command::new("/bin/sh").arg("-c").arg(bu_sys::os_str(&pager)).stdin(Stdio::piped()).spawn()?;
    if let Some(mut input) = child.stdin.take() {
        // The user can leave the pager before the end.
        let _ = input.write_all(text);
    }
    child.wait().map(drop)
}
