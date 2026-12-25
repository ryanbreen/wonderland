//! Logins that the user types, or that a program asks for.
use super::*;
use std::{os::fd::AsFd, process};

/// The password of --ask-password, from the terminal, or else from standard
/// input. None when there is none.
pub(super) fn password(opt: &Options) -> Option<OsString> {
    let prompt = match &opt.user {
        Some(user) => format!("Password for user {}: ", bu_quote::locale(user)),
        None => "Password: ".into(),
    };
    let terminal = OpenOptions::new().read(true).write(true).open("/dev/tty");
    let secret = match &terminal {
        Ok(terminal) => {
            let secret = bu_sys::accounts::session::read_password(terminal.as_fd(), &prompt);
            secret.ok()?.0.clone()
        }
        Err(_) => {
            bu_sys::eprint!("{prompt}");
            let mut line = Vec::new();
            io::stdin().lock().read_until(b'\n', &mut line).ok()?;
            line.pop_if(|end| *end == b'\n');
            line
        }
    };
    (!secret.is_empty()).then(|| OsStr::from_bytes(&secret).to_owned())
}

/// Put into a URL what it lacks of a login, which the program of --use-askpass
/// tells.
pub(super) fn login(program: &OsStr, url: &mut Url) -> Result<()> {
    let start = scheme(url);
    let host = line::bracketed(&url.host);
    let user = match &url.login {
        Some(login) if login.contains(&b':') => return Ok(()),
        Some(user) => url::decode(user),
        None => ask(program, &format!("Username for '{start}://{host}': "))?,
    };
    let shown = String::from_utf8_lossy(&user);
    let secret = ask(
        program,
        &format!("Password for '{start}://{shown}@{host}': "),
    )?;
    url.login = Some([escape(&user), escape(&secret)].join(&b':'));
    Ok(())
}
/// The first line that the program writes.
fn ask(program: &OsStr, prompt: &str) -> Result<Vec<u8>> {
    let name = program.to_string_lossy();
    let child = process::Command::new(program)
        .arg(prompt)
        .stdout(process::Stdio::piped())
        .spawn();
    let mut child = child.map_err(|e| {
        bu_sys::eprintln!("Error spawning {name}: {}", e.raw_os_error().unwrap_or(0));
        told(1)
    })?;
    let mut line = Vec::new();
    if let Some(output) = child.stdout.take() {
        BufReader::new(output).read_until(b'\n', &mut line)?;
    }
    child.wait()?;
    if line.is_empty() {
        bu_sys::eprintln!(
            "Error reading response from command \"{name} {prompt}\": Function not implemented"
        );
        return Err(told(1));
    }
    line.pop_if(|end| *end == b'\n');
    Ok(line)
}
/// A part of a login as a URL has it.
fn escape(part: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &b in part {
        match b {
            b'-' | b'.' | b'_' | b'~' => out.push(b),
            _ if b.is_ascii_alphanumeric() => out.push(b),
            _ => out.extend(format!("%{b:02X}").bytes()),
        }
    }
    out
}
