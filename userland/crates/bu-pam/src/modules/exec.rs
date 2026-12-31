//! A program of the administrator as a module: pam_exec(8).
use super::*;
use std::{
    ffi::OsStr,
    fs::OpenOptions,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, process::ExitStatusExt},
    process::{Command, Stdio},
};

/// The longest line of the program that is shown in one piece.
const LINE: u64 = 1 << 16;

pub fn run(call: &mut Call) -> Code {
    let mut wanted = None;
    let mut log = None;
    let (mut quiet, mut quiet_log, mut shows, mut exposes, mut effective) = (false, false, false, false, false);
    let mut args = call.args.iter();
    let program = loop {
        let Some(arg) = args.next() else {
            call.log(ERROR, "the rule names no program");
            return Code::ServiceErr;
        };
        match &arg[..] {
            b"debug" => {}
            b"quiet" => quiet = true,
            b"quiet_log" => quiet_log = true,
            b"stdout" => shows = true,
            b"expose_authtok" => exposes = true,
            b"seteuid" => effective = true,
            arg if arg.starts_with(b"type=") => wanted = Some(&arg[5..]),
            arg if arg.starts_with(b"log=") => log = Some(&arg[4..]),
            program => break program,
        }
    };
    let phase = match call.phase {
        Phase::Authenticate => "auth",
        Phase::Account => "account",
        Phase::Open => "open_session",
        Phase::Close => "close_session",
        _ => "password",
    };
    if wanted.is_some_and(|wanted| wanted != phase.as_bytes()) {
        return Code::Ignore;
    }
    // The program runs once, when there is a new password.
    if is_first_round(call) {
        return Code::Success;
    }
    let user = match call.user() {
        Ok(user) => user,
        Err(code) => return code,
    };
    let mut token = None;
    if exposes && matches!(call.phase, Phase::Authenticate | Phase::Update) {
        if call.pam.token.is_none() {
            match call.talk.ask(true, b"Password: ") {
                Ok(answer) => call.pam.token = Some(answer),
                Err(_) => return Code::AuthErr,
            }
        }
        token = call.pam.token.as_ref();
    }
    let shown = program.escape_ascii().to_string();
    let mut command = Command::new(OsStr::from_bytes(program));
    command.args(args.map(|arg| OsStr::from_bytes(arg))).env_clear();
    command.envs(call.pam.variables_of_programs().map(|(key, value)| (OsStr::from_bytes(key), OsStr::from_bytes(value))));
    let items = [("PAM_RHOST", Item::RemoteHost), ("PAM_RUSER", Item::RemoteUser), ("PAM_TTY", Item::Terminal)];
    for (key, item) in items {
        match call.item(item) {
            Some(value) => command.env(key, OsStr::from_bytes(value)),
            None => command.env_remove(key),
        };
    }
    command.env("PAM_USER", OsStr::from_bytes(&user)).env("PAM_SERVICE", call.pam.service()).env("PAM_TYPE", phase);
    let (real, own) = (call.pam.caller(), bu_sys::user_ids().1);
    if real != own {
        // The caller of a set-user-ID program must not reach the program half way.
        let group = if effective { bu_sys::effective_gid() } else { bu_sys::real_gid() };
        bu_sys::process::run_as(&mut command, if effective { own } else { real }, group);
    }
    command.stdin(if token.is_some() { Stdio::piped() } else { Stdio::null() });
    let mut output = None;
    let prepared = (|| {
        if shows {
            let (reader, writer) = io::pipe()?;
            command.stdout(writer.try_clone()?).stderr(writer);
            output = Some(reader);
        } else if let Some(path) = log {
            let mut file = OpenOptions::new().append(true).create(true).mode(0o644).custom_flags(rules::NONBLOCK)
                .open(OsStr::from_bytes(path))?;
            let now = bu_utmp::date(&bu_utmp::zone(), bu_utmp::now(), "%a %b %e %H:%M:%S %Y");
            file.write_all(format!("*** {now}\n").as_bytes())?;
            command.stdout(file.try_clone()?).stderr(file);
        } else {
            command.stdout(Stdio::null()).stderr(Stdio::null());
        }
        io::Result::Ok(())
    })();
    if let Err(error) = prepared {
        let what = log.map(|path| path.escape_ascii().to_string()).unwrap_or_default();
        call.log(ERROR, &why(&what, &error));
        return Code::SystemErr;
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            call.log(ERROR, &why(&shown, &error));
            let code = error.raw_os_error().unwrap_or(1);
            return failed(call, &format!("{shown} failed: exit code {code}"), quiet, quiet_log);
        }
    };
    // The ends that only the program keeps go with this.
    drop(command);
    if let (Some(mut input), Some(token)) = (child.stdin.take(), token) {
        // A program need not read it.
        let _ = input.write_all(&token.0);
    }
    if let Some(output) = output {
        let mut output = BufReader::new(output);
        let mut line = Vec::new();
        while (&mut output).take(LINE).read_until(b'\n', &mut line).is_ok_and(|count| count > 0) {
            call.talk.tell(false, line.strip_suffix(b"\n").unwrap_or(&line));
            line.clear();
        }
    }
    let status = loop {
        match child.wait() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            status => break status,
        }
    };
    match status {
        Ok(status) if status.success() => {
            // A program that was given the secret has checked it. What that is worth, the end of the
            // authentication says.
            if exposes && call.phase == Phase::Authenticate {
                call.pam.keep(SHOWN, Shown(user));
            }
            Code::Success
        }
        Ok(status) => {
            let how = match (status.code(), status.signal()) {
                (Some(code), _) => format!("exit code {code}"),
                (_, signal) => format!("caught signal {}", signal.unwrap_or_default()),
            };
            failed(call, &format!("{shown} failed: {how}"), quiet, quiet_log)
        }
        Err(error) => {
            call.log(ERROR, &why(&shown, &error));
            Code::SystemErr
        }
    }
}
fn failed(call: &mut Call, text: &str, quiet: bool, quiet_log: bool) -> Code {
    if !quiet_log {
        call.log(ERROR, text);
    }
    if !quiet {
        call.talk.tell(true, text.as_bytes());
    }
    Code::SystemErr
}
