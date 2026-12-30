//! Text that goes through the user's pager.
#![forbid(unsafe_code)]
use std::{
    env,
    ffi::{OsStr, OsString},
    io::{self, BufWriter, IsTerminal, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
    path::Path,
    process::{Command, Stdio},
};

/// The command that PAGER names. man(1) accepts shell quoting there, but no pipelines. Keep names
/// and content out of this: only the text goes to the pager, and only to its standard input.
pub fn command(value: &OsStr) -> io::Result<Command> {
    let mut args = Vec::new();
    let mut word = None::<Vec<u8>>;
    let mut quote = None;
    let mut bytes = value.as_bytes().iter().copied();
    while let Some(b) = bytes.next() {
        match b {
            b'\'' | b'"' if quote == Some(b) => quote = None,
            b'\'' | b'"' if quote.is_none() => {
                word.get_or_insert_default();
                quote = Some(b);
            }
            b'\\' if quote != Some(b'\'') => word.get_or_insert_default().push(
                bytes
                    .next()
                    .ok_or_else(|| io::Error::other("incomplete PAGER escape"))?,
            ),
            b'|' if quote.is_none() => {
                return Err(io::Error::other("PAGER cannot contain a pipeline"))
            }
            c if c.is_ascii_whitespace() && quote.is_none() => {
                args.extend(word.take().map(OsString::from_vec))
            }
            _ => word.get_or_insert_default().push(b),
        }
    }
    if quote.is_some() {
        return Err(io::Error::other("unclosed PAGER quote"));
    }
    args.extend(word.map(OsString::from_vec));
    let (program, rest) = args
        .split_first()
        .ok_or_else(|| io::Error::other("empty PAGER"))?;
    let mut cmd = Command::new(program);
    cmd.args(rest);
    Ok(cmd)
}

/// Start the pager, and give it what `write` writes. Without a default pager on this system, the
/// text goes to standard output.
pub fn feed(
    mut pager: Command,
    default: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    bu_sys::launch::with_pager_signals(|| {
        let mut child = match pager.stdin(Stdio::piped()).spawn() {
            Err(e) if default && e.kind() == io::ErrorKind::NotFound => return plain(write),
            result => result?,
        };
        let mut stdin = child.stdin.take().unwrap();
        let sent = bu_sys::unbroken(|| write(&mut stdin))?;
        drop(stdin);
        let status = child.wait()?;
        if !status.success() {
            return Err(io::Error::other(format!("pager: {status}")));
        }
        match sent {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            other => other,
        }
    })
}

/// Whether the output has colors: on a terminal that knows them, or as SYSTEMD_COLORS says.
pub fn colors() -> bool {
    let set = env::var("SYSTEMD_COLORS").ok();
    match set.as_deref() {
        Some("0" | "no" | "n" | "false" | "f" | "off") => false,
        Some(value) if !value.is_empty() => true,
        _ => {
            let able = env::var_os("TERM").is_some_and(|term| term != "dumb" && !term.is_empty());
            able && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
                && io::stdout().is_terminal()
        }
    }
}

/// The columns of the output, or `None` if it is no terminal and COLUMNS says nothing.
pub fn columns() -> Option<usize> {
    let set = env::var("COLUMNS")
        .ok()
        .and_then(|value| value.parse().ok());
    let terminal = || bu_sys::terminal_columns(io::stdout().as_fd()).map(usize::from);
    set.or_else(terminal).filter(|&columns| columns > 0)
}

fn plain(write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    let mut out = BufWriter::new(bu_sys::stdout());
    write(&mut out)?;
    out.flush()
}

/// Show what `write` writes, on a terminal and if `wanted` with the pager of SYSTEMD_PAGER or PAGER,
/// else less. An empty value, and cat, mean none.
pub fn show(wanted: bool, write: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
    show_from(wanted, false, write)
}

/// The same, and less begins at the end.
pub fn show_from(
    wanted: bool,
    end: bool,
    write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
) -> io::Result<()> {
    let own = ["SYSTEMD_PAGER", "PAGER"].iter().find_map(env::var_os);
    let none = own.as_ref().is_some_and(|p| p.is_empty() || p == "cat");
    if !wanted || none || !io::stdout().is_terminal() {
        return plain(write);
    }
    // Under sudo, a pager that starts programs or opens files would do that with more rights than
    // the rule for this command gives.
    let raised = env::var_os("SUDO_UID").is_some();
    let own = own.filter(|_| !raised);
    let mut pager = command(own.as_deref().unwrap_or(OsStr::new("less")))?;
    if end && Path::new(pager.get_program()).file_name() == Some(OsStr::new("less")) {
        pager.arg("+G");
    }
    pager.env(
        "LESS",
        env::var_os("SYSTEMD_LESS").unwrap_or("FRSXMK".into()),
    );
    if raised {
        pager.env("LESSSECURE", "1");
    }
    if env::var_os("LESSCHARSET").is_none() {
        pager.env("LESSCHARSET", "utf-8");
    }
    feed(pager, own.is_none(), |out| {
        let mut out = BufWriter::new(out);
        write(&mut out)?;
        out.flush()
    })
}
