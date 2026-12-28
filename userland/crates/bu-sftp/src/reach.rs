//! The command that leads to a server: ssh, or a server that runs on this computer.
use crate::{address::Address, pipe::Pipe, Server, Told};
use bu_sys::os_str;
use std::{ffi::OsString, process::Command};

/// What the options say about ssh.
#[derive(Default)]
pub struct Reach {
    /// The program of -S.
    pub program: Option<OsString>,
    /// Words for it, in their order.
    pub words: Vec<OsString>,
    pub port: Option<u16>,
    /// The subsystem or the program of -s, and the server on this computer of -D.
    pub server: Option<Vec<u8>>,
    pub direct: Option<Vec<u8>>,
}
/// ssh is there for SFTP alone, whatever its configuration says.
pub const ALWAYS: [&str; 6] = [
    "-oForwardX11=no",
    "-oPermitLocalCommand=no",
    "-oClearAllForwardings=yes",
    "-oRemoteCommand=none",
    "-oRequestTTY=no",
    "-oControlMaster=no",
];
impl Reach {
    pub fn word(&mut self, word: &[u8]) {
        self.words.push(os_str(word).to_owned());
    }
    /// ssh with all options but the host.
    pub fn command(&self) -> Command {
        let mut command = Command::new(self.program.as_deref().unwrap_or("ssh".as_ref()));
        command.args(ALWAYS).args(&self.words);
        // -A and an -o of the user come earlier, and the first value counts.
        command.arg("-oForwardAgent=no");
        command
    }
    /// Reach the server of an address. Errors have been told.
    pub fn open(&self, to: &Address, survives: bool) -> Result<Server, Told> {
        if let Some(direct) = &self.direct {
            let words = bu_ssh::config::words(direct).unwrap_or_default();
            let Some((program, words)) = words.split_first() else {
                crate::say("the command of -D is empty, or a quote in it has no end");
                return Err(Told);
            };
            let mut command = Command::new(os_str(program));
            command.args(words.iter().map(|word| os_str(word)));
            return Pipe::start(command, survives);
        }
        let server = self.server.as_deref().unwrap_or(b"sftp");
        let more: &[&str] = if server.contains(&b'/') { &[] } else { &["-s"] };
        Pipe::start(
            place(self.command(), to, self.port, more, &[server]),
            survives,
        )
    }
    /// Run a command at an address, with pipes to it. Errors have been told.
    pub fn run(&self, to: &Address, line: &[u8]) -> Result<Pipe, Told> {
        Pipe::open(place(self.command(), to, self.port, &[], &[line]), false)
    }
    /// The same with nothing to read, for a command that reaches yet another computer: it can use what
    /// the configuration lends it for that.
    pub fn alone(&self, to: &Address, words: &[&[u8]]) -> Command {
        let mut command = Command::new(self.program.as_deref().unwrap_or("ssh".as_ref()));
        command.args(ALWAYS).args(&self.words);
        place(command, to, self.port, &["-n"], words)
    }
}
/// Have ssh lead to an address, and to a command there.
fn place(
    mut command: Command,
    to: &Address,
    port: Option<u16>,
    more: &[&str],
    words: &[&[u8]],
) -> Command {
    if let Some(port) = to.port.or(port) {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(user) = &to.user {
        command.arg("-l").arg(os_str(user));
    }
    command.args(more).arg("--").arg(os_str(&to.host));
    command.args(words.iter().map(|word| os_str(word)));
    command
}
