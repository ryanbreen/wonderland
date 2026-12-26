//! The files that a shell runs before its first command and after its last
//! one, which bash(1) lists under INVOCATION.
use crate::{
    ast::Bytes,
    complain, edit,
    input::Input,
    script::Script,
    shell::{Call, Opt, Shell, Unwind},
    toggles::{self, Toggle},
};
use bu_diag::file_error;
use std::{ffi::OsStr, fs, io, ops::ControlFlow, os::unix::ffi::OsStrExt, path::Path};

/// The files of the system, as Debian's bash(1) names them.
const PROFILE: &[u8] = b"/etc/profile";
const INTERACTIVE: &[u8] = b"/etc/bash.bashrc";
const LOGOUT: &[u8] = b"/etc/bash.bash_logout";
/// The debugger that Debian's package bashdb installs.
const DEBUGGER: &[u8] = b"/usr/share/bashdb/bashdb-main.inc";

/// What the long options of bash ask for.
#[derive(Default)]
pub struct Startup {
    pub login: bool,
    /// `--noprofile`: a login shell does not run its files.
    pub no_profile: bool,
    /// `--norc`: a shell at a prompt does not run its files.
    pub no_rc: bool,
    /// `--rcfile`: the user's file for a shell at a prompt.
    pub rc: Option<Bytes>,
    /// `--noediting`: the terminal edits the lines.
    pub no_editing: bool,
    /// `--debugger`: run the debugger first.
    pub debugger: bool,
    /// `--pretty-print`: print the commands and do not run them.
    pub pretty: bool,
}

impl Shell {
    /// Run the files that come before the first command. `named_sh` is
    /// whether bash runs under that name.
    pub fn run_startup_files(
        &mut self,
        startup: &Startup,
        login: bool,
        named_sh: bool,
    ) -> ControlFlow<()> {
        // What these files do depends on variables that the caller chose, and
        // with -p they would run with the privilege.
        if self.bash && self.is_other_user() {
            return ControlFlow::Continue(());
        }
        // With --posix, bash reads no profile, but under the name sh it does.
        let reads = !self.bash || self.lenient() || named_sh;
        if login && reads && !startup.no_profile {
            self.run_profiles()?;
        }
        let quiet = self.interactive || login || startup.no_rc || named_sh;
        if !quiet && self.is_remote() {
            self.run_file(INTERACTIVE, true)?;
            return self.run_rc(startup);
        }
        if !self.lenient() {
            return if self.interactive {
                self.run_named(b"ENV")
            } else {
                ControlFlow::Continue(())
            };
        }
        if self.interactive {
            if login || startup.no_rc {
                return ControlFlow::Continue(());
            }
            self.run_file(INTERACTIVE, true)?;
            return self.run_rc(startup);
        }
        self.run_named(b"BASH_ENV")
    }

    /// Run the debugger, which stays in charge through its traps. A shell
    /// that starts with `extdebug` has it too.
    pub fn run_debugger(&mut self) -> ControlFlow<()> {
        self.toggles.set(Toggle::ExtDebug, true);
        let there = Path::new(OsStr::from_bytes(DEBUGGER)).exists();
        let result = self.run_file(DEBUGGER, false);
        if !there {
            let reason = b"warning: cannot start debugger; debugging mode disabled";
            complain(self, reason);
        }
        let on = there && self.toggles.is(Toggle::ExtDebug);
        // A name of the table is no error.
        let _ = toggles::set_named(self, b"extdebug", on);
        result
    }

    /// Whether sshd started this shell for one command. bash(1) then reads
    /// the file for a prompt.
    fn is_remote(&self) -> bool {
        let first = self.value(b"SHLVL").is_some_and(|level| level == b"1");
        let named = |name: &&str| self.value(name.as_bytes()).is_some();
        let here = self.bash && first && self.from_string;
        here && ["SSH_CLIENT", "SSH2_CLIENT"].iter().any(|name| named(name))
    }

    fn run_rc(&mut self, startup: &Startup) -> ControlFlow<()> {
        match &startup.rc {
            Some(name) => self.run_file(name, true),
            None => self.run_own(b"/.bashrc"),
        }
    }

    /// Run a file in the home directory.
    fn run_own(&mut self, name: &[u8]) -> ControlFlow<()> {
        match self.home() {
            Some(home) if !home.is_empty() => self.run_file(&[&home[..], name].concat(), true),
            _ => ControlFlow::Continue(()),
        }
    }

    /// Whether the shell started for another user than the one it runs as.
    /// Without -p it is that user's now.
    fn is_other_user(&self) -> bool {
        self.guarded_start && !self.option(Opt::Privileged) || edit::raised()
    }

    /// Run the file that a variable names, unless the privilege was raised.
    fn run_named(&mut self, variable: &[u8]) -> ControlFlow<()> {
        if self.guarded_start || edit::raised() {
            return ControlFlow::Continue(());
        }
        let Some(name) = self.value(variable).filter(|name| !name.is_empty()) else {
            return ControlFlow::Continue(());
        };
        let Ok(mut name) = self.expand_prompt(name) else {
            return ControlFlow::Continue(());
        };
        if self.bash && (name == b"~" || name.starts_with(b"~/")) {
            let home = self.home().unwrap_or_default();
            name.splice(..1, home);
        }
        self.run_file(&name, self.bash)
    }

    /// A login shell runs the system's profile, and then the user's own.
    fn run_profiles(&mut self) -> ControlFlow<()> {
        self.run_file(PROFILE, true)?;
        let home = self.home().filter(|home| !home.is_empty());
        let Some(home) = home.filter(|_| !self.is_other_user()) else {
            return ControlFlow::Continue(());
        };
        let own = [&b"/.bash_profile"[..], b"/.bash_login"].into_iter();
        let own = own.filter(|_| self.lenient());
        let mut files = own.map(|name| [&home[..], name].concat());
        // One that cannot be read gives a message, and not another file.
        let there = |path: &Bytes| {
            let found = fs::metadata(OsStr::from_bytes(path));
            !found.is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
        };
        let first = files.find(there);
        let first = first.unwrap_or_else(|| [&home[..], b"/.profile"].concat());
        self.run_file(&first, true)
    }

    /// Run a file before the first command. A failure in it does not end the
    /// session, and `exit` does.
    fn run_file(&mut self, name: &[u8], optional: bool) -> ControlFlow<()> {
        let script = Script::open(name).and_then(|script| {
            let path = Path::new(OsStr::from_bytes(name));
            if self.bash && fs::metadata(path)?.is_dir() {
                return Err(io::ErrorKind::IsADirectory.into());
            }
            Ok(script)
        });
        let script = match script {
            Ok(script) => script,
            Err(error) if optional && error.kind() == io::ErrorKind::NotFound => {
                return ControlFlow::Continue(());
            }
            Err(error) if error.kind() == io::ErrorKind::IsADirectory => {
                complain(self, &[name, b": is a directory"].concat());
                return ControlFlow::Continue(());
            }
            Err(error) => {
                let reason = file_error(&error);
                complain(self, &[name, b": ", reason.as_bytes()].concat());
                return ControlFlow::Continue(());
            }
        };
        self.scripts.push(script);
        // `return` ends the file, as in one that `.` reads.
        self.returns += 1;
        // `$-` names what a shell reads only later.
        let from_stdin = self.from_stdin;
        if self.bash {
            self.from_stdin &= !self.starting;
            self.calls.push(Call {
                name: b"source".to_vec(),
                file: name.into(),
                line: 0,
            });
        }
        let source = self
            .bash
            .then(|| std::mem::replace(&mut self.source, name.to_vec()));
        let counted = self.count_arguments(&[name.to_vec()]);
        let mut input = Input::script();
        let result = loop {
            let result = self.run(&mut input, "");
            if !matches!(result, Err(Unwind::Restart)) {
                break result;
            }
        };
        if counted {
            self.arguments.pop();
        }
        if let Some(source) = source {
            self.source = source;
        }
        if self.bash {
            self.calls.pop();
        }
        self.from_stdin = from_stdin;
        self.returns -= 1;
        self.scripts.pop();
        match result {
            Err(Unwind::Exit) => return ControlFlow::Break(()),
            Err(Unwind::Return) if self.bash => self.status = self.before_return,
            _ => {}
        }
        ControlFlow::Continue(())
    }

    /// Run the files of a login shell that `exit` or the end of its input
    /// leaves. They do not run with a raised privilege. They start with the
    /// status of the last command, and can use `exit` to give another one than
    /// `status`. Without that, the status is the one of their last command.
    pub fn log_out(&mut self, status: Option<i32>) {
        let login = self.bash && self.toggles.is(Toggle::LoginShell) && self.subshells == 0;
        let login = login && !edit::raised();
        let first = login && !std::mem::replace(&mut self.logged_out, true);
        let ended = first
            && (self.run_own(b"/.bash_logout").is_break()
                || self.run_file(LOGOUT, true).is_break());
        if let Some(status) = status.filter(|_| !ended) {
            self.status = status;
        }
    }
}
