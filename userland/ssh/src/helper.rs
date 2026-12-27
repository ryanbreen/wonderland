//! KnownHostsCommand: a program that writes lines of known hosts on its standard output.
use crate::{
    config::tokens,
    log,
    options::{Exit, Plan},
    trust::print,
};
use bu_ssh::{
    certificate::Certificate,
    config::{shown, words},
    key::encode,
    wire::Fields,
};
use std::{
    fs,
    os::unix::process::ExitStatusExt,
    path::Path,
    process::{Command, Stdio},
};

/// Run the program, if there is one. `reason` is what %I stands for, and the key is none while
/// the server has not shown it. The answer is a name for its lines, and the lines.
pub fn ask(
    plan: &Plan,
    reason: &str,
    host: &str,
    key: Option<&[u8]>,
) -> Result<Option<(String, Vec<u8>)>, Exit> {
    let Some(command) = plan.settings.some("knownhostscommand") else {
        return Ok(None);
    };
    let name = format!("KnownHostsCommand-{reason}");
    let mut all = tokens(&plan.settings, &plan.facts);
    all.set(b'H', host);
    all.set(b'I', reason);
    let (mut code, mut kind, mut sum) = (b"NONE".to_vec(), b"NONE".to_vec(), "NONE".to_string());
    if let Some(key) = key {
        let plain = Certificate::read(key).map_or_else(|_| key.to_vec(), |own| own.key);
        code = encode(key);
        kind = Fields(key).string().unwrap_or_default().to_vec();
        sum = print(plan, &plain);
    }
    all.set(b'K', code);
    all.set(b't', kind);
    all.set(b'f', sum);
    let words = words(command).unwrap_or_default();
    let words: Result<Vec<_>, _> = words.iter().map(|word| all.expand(word, false)).collect();
    let words = words.map_err(|why| {
        log::fatal(&format!("KnownHostsCommand: {why}"));
        Exit(255)
    })?;
    let Some((program, rest)) = words.split_first() else {
        return Ok(None);
    };
    let path = Path::new(bu_sys::os_str(program));
    if !path.is_absolute() {
        log::error(&format!("{name} path is not absolute"));
        return Ok(None);
    }
    if let Err(error) = fs::metadata(path) {
        let (program, why) = (shown(program), bu_diag::file_error(&error));
        log::error(&format!("Could not stat {name} \"{program}\": {why}"));
        return Ok(None);
    }
    // For the messages, a word with a space has quotes around it.
    let quoted = |word: &Vec<u8>| match word.contains(&b' ') {
        true => format!("\"{}\"", shown(word)),
        false => shown(word),
    };
    let line = words.iter().map(quoted).collect::<Vec<_>>().join(" ");
    let failed = || {
        log::fatal("KnownHostsCommand failed");
        Exit(255)
    };
    let mut child = Command::new(path);
    child.args(rest.iter().map(|word| bu_sys::os_str(word)));
    child.stdin(Stdio::null()).stderr(Stdio::inherit());
    let done = child.output().map_err(|error| {
        let why = bu_diag::file_error(&error);
        log::error(&format!("{name} {line}: {why}"));
        failed()
    })?;
    match (done.status.code(), done.status.signal()) {
        (Some(0), _) => Ok(Some((name, done.stdout))),
        (_, Some(signal)) => {
            log::error(&format!("{name} {line} exited on signal {signal}"));
            Err(failed())
        }
        (code, _) => {
            let code = code.unwrap_or(255);
            log::info(&format!("{name} {line} failed, status {code}"));
            Err(failed())
        }
    }
}
