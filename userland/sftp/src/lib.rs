//! sftp(1): copy and manage files on another computer.
#![forbid(unsafe_code)]

mod list;
mod options;
mod session;
mod typing;
mod words;

use bu_diag::file_error;
use bu_sftp::{copy::print, meter::Meter, pipe, say, shown, stop, Result, Server};
use bu_ssh::log;
use session::{End, Session};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, BufRead, BufReader, IsTerminal, Write},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
};
use typing::Typing;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let words: Vec<Vec<u8>> = argv.skip(1).map(OsStringExt::into_vec).collect();
    let text = match words.first().map(Vec::as_slice) {
        Some(b"--help") => Some(include_str!("help.txt").to_owned()),
        Some(b"--version") => {
            let line = bu_diag::version_line("sftp", env!("CARGO_PKG_VERSION"));
            Some(line + "\n")
        }
        _ => None,
    };
    if let Some(text) = text {
        let mut out = io::stdout();
        return match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                say(&format!("sftp: standard output: {}", file_error(&error)));
                ExitCode::FAILURE
            }
        };
    }
    let plan = match options::read(&words) {
        Ok(plan) => plan,
        Err(status) => return ExitCode::from(status),
    };
    let mut input: Box<dyn BufRead> = match plan.batch.as_deref() {
        None | Some(b"-") => Box::new(io::stdin().lock()),
        Some(name) => match File::open(bu_sys::os_str(name)) {
            Ok(file) => Box::new(BufReader::new(file)),
            Err(error) => {
                say(&format!("{} ({}).", file_error(&error), shown(name)));
                return ExitCode::from(255);
            }
        },
    };
    let Ok(server) = plan.reach.open(&plan.to, true) else {
        return ExitCode::from(255);
    };
    stop::stay();
    if !plan.quiet {
        let place = match &plan.reach.direct {
            Some(server) => format!("Attached to {}.", shown(&server.join(&b' '))),
            None => format!("Connected to {}.", shown(&plan.to.host)),
        };
        log::plain(&place);
    }
    bu_sftp::tell(true);
    match talk(&plan, server, &mut *input) {
        Ok(status) => ExitCode::from(status),
        Err(_) if stop::ends() => ExitCode::from(1),
        Err(lost) => {
            pipe::ended(&lost.0);
            ExitCode::from(255)
        }
    }
}
fn talk(plan: &options::Plan, mut server: Server, input: &mut dyn BufRead) -> Result<u8> {
    let meter = Meter::new(!plan.quiet && io::stdout().is_terminal(), plan.tuning.limit);
    plan.tuning.fit(&mut server, &meter)?;
    let Some(mut session) = Session::new(server, plan.how, meter, !plan.quiet)? else {
        return Ok(255);
    };
    if let Some(path) = &plan.to.path {
        if let Some(fine) = session.begin(path, plan.local.as_deref())? {
            session.server.carrier().end();
            return Ok(u8::from(!fine));
        }
    }
    let batch = plan.batch.is_some();
    let typed = !batch && io::stdin().is_terminal();
    let mut typing = (typed && io::stdout().is_terminal()).then(Typing::new);
    let mut status = 0;
    loop {
        if typed && typing.is_none() {
            let mut out = io::stdout();
            let _ = out.write_all(b"sftp> ").and_then(|()| out.flush());
        }
        let read = match &mut typing {
            Some(typing) => typing.line(&mut session),
            None => line(input, typed),
        };
        let line = match read {
            Ok(Some(line)) => line,
            Ok(None) => {
                if typed && typing.is_none() {
                    print("");
                }
                break;
            }
            Err(error) => {
                say(&format!("standard input: {}", file_error(&error)));
                status = 1;
                break;
            }
        };
        // A - lets the command fail, and an @ hides it, in either order.
        let (mut hides, mut dares) = (false, false);
        let mut command = line.trim_ascii_start();
        while let Some((mark @ (b'-' | b'@'), rest)) = command.split_first() {
            match mark {
                b'@' => hides = true,
                _ => dares = true,
            }
            command = rest.trim_ascii_start();
        }
        if !typed && !hides {
            print(&format!("sftp> {}", shown(&line)));
        }
        match session.run(command)? {
            End::Quit => break,
            End::Failed if batch && !dares => {
                status = 1;
                break;
            }
            End::Failed | End::Fine => {}
        }
        if stop::ends() {
            status = 1;
            break;
        }
    }
    session.server.carrier().end();
    Ok(status)
}
/// The next line, without its end. The interrupt key begins a new one.
fn line(input: &mut dyn BufRead, typed: bool) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    loop {
        let there = match input.fill_buf() {
            Ok(there) => there,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                if stop::ends() {
                    return Ok(None);
                }
                stop::clear();
                line.clear();
                if typed {
                    print("");
                    return Ok(Some(line));
                }
                continue;
            }
            Err(error) => return Err(error),
        };
        if there.is_empty() {
            return Ok(Some(line).filter(|line| !line.is_empty()));
        }
        let end = there.iter().position(|b| *b == b'\n');
        let size = end.map_or(there.len(), |end| end + 1);
        line.extend_from_slice(&there[..end.unwrap_or(size)]);
        input.consume(size);
        if end.is_some() {
            return Ok(Some(line));
        }
    }
}
