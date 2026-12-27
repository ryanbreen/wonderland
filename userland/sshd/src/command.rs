//! The programs of AuthorizedKeysCommand and AuthorizedPrincipalsCommand, which write lines about
//! a login on their standard output.
use crate::{
    access::{check_path, Call},
    journal::fault,
    session::fresh_signals,
};
use bu_accounts::{Account, Database};
use bu_ssh::config::shown;
use bu_sys::{
    accounts::session::close_from,
    launch::redirect,
    shell::{fork, wait, Environment, Fork},
    signal,
};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, PipeReader, PipeWriter, Read},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::exit,
    thread::sleep,
    time::{Duration, Instant},
};

/// The longest line. A certificate in a line of text has less than this.
const LINE: usize = 1 << 20;

/// Run the program, and hand each line that it writes to `each`. An error says why its lines do
/// not count.
pub fn run(call: &Call, each: &mut dyn FnMut(&[u8])) -> Result<(), String> {
    let name = shown(&call.words[0]);
    let said = |error: io::Error| format!("{name}: {}", bu_diag::file_error(&error));
    // Whoever can change the program says who logs in.
    let path = fs::canonicalize(OsStr::from_bytes(&call.words[0])).map_err(said)?;
    check_path(&path, [0, 0], false).map_err(|why| format!("{name}: {why}"))?;
    let accounts = Database::read_for_login(Path::new("/")).map_err(|_| "no accounts")?;
    let user = shown(&call.user);
    let account = accounts.account(&user);
    let account = account.ok_or_else(|| format!("{name}: no user {user} to run it"))?;
    let own = bu_sys::user_ids().1;
    if own != 0 && own != account.uid {
        return Err(format!(
            "{name}: only a server of root's can run it as {user}"
        ));
    }
    let (out, end) = io::pipe().map_err(said)?;
    let pid = match fork().map_err(said)? {
        Fork::Child => {
            drop(out);
            let why = become_it(call, &path, &account, end);
            fault!("sshd: {name}: {why}");
            exit(255)
        }
        Fork::Parent(pid) => pid,
    };
    drop(end);
    let done = read(out, call.until, each);
    if done.is_err() {
        // It leads a group of its own.
        let _ = signal::kill(-pid, signal::SIGKILL);
    }
    let status = loop {
        match wait(pid, done.is_err(), false) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(said(e)),
            Ok(Some((_, status))) => break status,
            // It has closed its output, and goes on.
            Ok(None) if call.until.is_some_and(|end| end <= Instant::now()) => {
                let _ = signal::kill(-pid, signal::SIGKILL);
                sleep(Duration::from_millis(1));
            }
            Ok(None) => sleep(Duration::from_millis(5)),
        }
    };
    done.map_err(|why| format!("{name}: {why}"))?;
    match status.success() {
        true => Ok(()),
        false => Err(format!("{name} failed: {status}")),
    }
}

/// The answer is why the program does not run.
fn become_it(call: &Call, path: &Path, account: &Account, end: PipeWriter) -> String {
    let prepare = || -> Result<(), String> {
        let said = |error: io::Error| bu_diag::file_error(&error).to_string();
        fresh_signals();
        bu_sys::process::setsid().map_err(said)?;
        redirect(&File::open("/dev/null").map_err(said)?.as_fd(), 0).map_err(said)?;
        redirect(&end.as_fd(), 1).map_err(said)?;
        std::env::set_current_dir("/").map_err(said)?;
        if bu_sys::user_ids().1 == 0 {
            bu_login::session::take_identity(account)?;
        }
        bu_sys::replace_umask(0o022);
        close_from(3).map_err(said)
    };
    if let Err(why) = prepare() {
        return why;
    }
    let variables = [
        ("USER", &account.name[..]),
        ("HOME", &account.home),
        ("LOGNAME", &account.name),
        ("PATH", "/usr/local/bin:/usr/bin:/bin"),
    ];
    let variables = variables.map(|(name, value)| (OsString::from(name), OsString::from(value)));
    let words: Vec<&OsStr> = call
        .words
        .iter()
        .map(|word| OsStr::from_bytes(word))
        .collect();
    let error =
        Environment::new(&variables).exec_first(&[path.as_os_str().as_bytes().to_vec()], &words);
    bu_diag::file_error(&error).to_string()
}

fn read(
    mut out: PipeReader,
    until: Option<Instant>,
    each: &mut dyn FnMut(&[u8]),
) -> Result<(), String> {
    let said = |error: io::Error| bu_diag::file_error(&error).to_string();
    let mut held: Vec<u8> = Vec::new();
    let mut piece = [0; 16 << 10];
    loop {
        let left = match until {
            None => -1,
            Some(end) => match end.checked_duration_since(Instant::now()) {
                None => return Err("it takes longer than the login may".into()),
                Some(left) => i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1),
            },
        };
        match bu_sys::terminal::poll_inputs(&[out.as_fd()], left) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(said(e)),
            Ok(ready) if ready != [true] => continue,
            Ok(_) => {}
        }
        let n = match out.read(&mut piece) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            n => n.map_err(said)?,
        };
        if n == 0 {
            each(&held);
            return Ok(());
        }
        let mut new = &piece[..n];
        while let Some(at) = new.iter().position(|b| *b == b'\n') {
            held.extend(&new[..at]);
            each(&held);
            held.clear();
            new = &new[at + 1..];
        }
        held.extend(new);
        if held.len() > LINE {
            return Err("it writes a line that is too long".into());
        }
    }
}
