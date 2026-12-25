//! The commands and what `help` says about them.
use std::io::{self, Write};

pub struct Command {
    pub name: &'static str,
    help: &'static str,
    /// It works without a connection.
    pub alone: bool,
    /// `proxy` can run it.
    pub proxy: bool,
    /// It ends with the bell, if that is on.
    pub bell: bool,
}

const fn entry(name: &'static str, kind: &str, help: &'static str) -> Command {
    let kind = kind.as_bytes();
    Command {
        name,
        help,
        alone: kind[0] == b'a',
        proxy: kind[1] == b'p',
        bell: kind[2] == b'b',
    }
}

/// `a` marks the commands that work alone, `p` those for `proxy`, and `b`
/// those that ring the bell.
#[rustfmt::skip]
const COMMANDS: [Command; 77] = [
    entry("!", "a--", "escape to the shell"),
    entry("$", "a-b", "execute macro"),
    entry("account", "-p-", "send account command to remote server"),
    entry("append", "-pb", "append to a file"),
    entry("ascii", "-p-", "set ascii transfer type"),
    entry("bell", "a--", "beep when command completed"),
    entry("binary", "-p-", "set binary transfer type"),
    entry("bye", "a--", "terminate ftp session and exit"),
    entry("case", "ap-", "toggle mget upper/lower case id mapping"),
    entry("cd", "-p-", "change remote working directory"),
    entry("cdup", "-p-", "change remote working directory to parent directory"),
    entry("chmod", "-p-", "change file permissions of remote file"),
    entry("close", "-p-", "terminate ftp session"),
    entry("cr", "a--", "toggle carriage return stripping on ascii gets"),
    entry("delete", "-p-", "delete remote file"),
    entry("debug", "a--", "toggle/set debugging mode"),
    entry("dir", "-pb", "list contents of remote directory"),
    entry("disconnect", "-p-", "terminate ftp session"),
    entry("epsv4", "a--", "toggle the use of EPRT/EPSV for IPv4"),
    entry("form", "-p-", "set file transfer format"),
    entry("get", "-pb", "receive file"),
    entry("glob", "a--", "toggle metacharacter expansion of local file names"),
    entry("hash", "a--", "toggle printing `#' for each buffer transferred"),
    entry("help", "ap-", "print local help information"),
    entry("idle", "-p-", "get (set) idle timer on remote side"),
    entry("image", "-p-", "set binary transfer type"),
    entry("ipany", "a--", "allow all address families"),
    entry("ipv4", "a--", "select only IPv4 addresses"),
    entry("ipv6", "a--", "select only IPv6 addresses"),
    entry("lcd", "a--", "change local working directory"),
    entry("lpwd", "a--", "print local working directory"),
    entry("ls", "-pb", "list contents of remote directory"),
    entry("macdef", "a--", "define a macro"),
    entry("mdelete", "-pb", "delete multiple files"),
    entry("mdir", "-pb", "list contents of multiple remote directories"),
    entry("mget", "-pb", "get multiple files"),
    entry("mkdir", "-p-", "make directory on the remote machine"),
    entry("mls", "-pb", "list contents of multiple remote directories"),
    entry("mode", "-p-", "set file transfer mode"),
    entry("modtime", "-p-", "show last modification time of remote file"),
    entry("mput", "-pb", "send multiple files"),
    entry("newer", "-pb", "get file if remote file is newer than local file "),
    entry("nmap", "ap-", "set templates for default file name mapping"),
    entry("nlist", "-pb", "nlist contents of remote directory"),
    entry("ntrans", "ap-", "set translation table for default file name mapping"),
    entry("open", "ap-", "connect to remote tftp"),
    entry("passive", "a--", "enter passive transfer mode"),
    entry("prompt", "a--", "force interactive prompting on multiple commands"),
    entry("proxy", "ap-", "issue command on alternate connection"),
    entry("sendport", "a--", "toggle use of PORT cmd for each data connection"),
    entry("put", "-pb", "send one file"),
    entry("pwd", "-p-", "print working directory on remote machine"),
    entry("quit", "a--", "terminate ftp session and exit"),
    entry("quote", "-p-", "send arbitrary ftp command"),
    entry("recv", "-pb", "receive file"),
    entry("reget", "-pb", "get file restarting at end of local file"),
    entry("rstatus", "-p-", "show status of remote machine"),
    entry("rhelp", "-p-", "get help from remote server"),
    entry("rename", "-p-", "rename file"),
    entry("reset", "-p-", "clear queued command replies"),
    entry("restart", "-p-", "restart file transfer at bytecount"),
    entry("rmdir", "-p-", "remove directory on the remote machine"),
    entry("runique", "ap-", "toggle store unique for local files"),
    entry("send", "-pb", "send one file"),
    entry("site", "-p-", "send site specific command to remote server\n\t\tTry \"rhelp site\" or \"site help\" for more information"),
    entry("size", "-p-", "show size of remote file"),
    entry("status", "ap-", "show current status"),
    entry("struct", "-p-", "set file transfer structure"),
    entry("system", "-p-", "show remote system type"),
    entry("sunique", "ap-", "toggle store unique on remote machine"),
    entry("tenex", "-p-", "set tenex file transfer type"),
    entry("trace", "a--", "toggle packet tracing"),
    entry("type", "-p-", "set file transfer type"),
    entry("user", "-p-", "send new user information"),
    entry("umask", "-p-", "get (set) umask on remote side"),
    entry("verbose", "a--", "toggle verbose mode"),
    entry("?", "ap-", "print local help information"),
];
/// Another name for `quit`, which `help` does not list.
const EXIT: Command = entry("exit", "a--", "");

/// The name that `text` is or begins.
fn find<'a>(
    text: &[u8],
    commands: impl Iterator<Item = &'a Command>,
) -> Result<&'a Command, &'static str> {
    let mut found = Err("?Invalid");
    for command in commands.filter(|c| c.name.as_bytes().starts_with(text)) {
        if command.name.len() == text.len() {
            return Ok(command);
        }
        found = match found {
            Err("?Invalid") => Ok(command),
            _ => Err("?Ambiguous"),
        };
    }
    found
}
pub fn command(text: &[u8]) -> Result<&'static Command, &'static str> {
    find(text, COMMANDS.iter().chain([&EXIT]))
}

/// Without names, list the commands, or those for `proxy`.
pub fn help(names: &[Vec<u8>], proxy: bool) -> io::Result<()> {
    const COLUMNS: usize = 5;
    let mut out = io::stdout().lock();
    for name in names {
        match find(name, COMMANDS.iter()) {
            Ok(command) => writeln!(out, "{:<10}\t{}", command.name, command.help)?,
            Err(why) => {
                out.write_all(&[why.as_bytes(), b" help command ", name, b"\n"].concat())?
            }
        }
    }
    if !names.is_empty() {
        return Ok(());
    }
    writeln!(out, "Commands may be abbreviated.  Commands are:\n")?;
    let rows = COMMANDS.len().div_ceil(COLUMNS);
    for row in 0..rows {
        let mut line = String::new();
        for (at, command) in COMMANDS.iter().skip(row).step_by(rows).enumerate() {
            if at > 0 {
                line.push('\t');
                let used = COMMANDS[row + (at - 1) * rows].name.len();
                line.extend((used < 8).then_some('\t'));
            }
            if proxy && !command.proxy {
                line.extend(std::iter::repeat_n(' ', command.name.len()));
            } else {
                line.push_str(command.name);
            }
        }
        writeln!(out, "{line}")?;
    }
    Ok(())
}
