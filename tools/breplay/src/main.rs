//! Run one suite, or every suite, against verified, prebuilt commands.
#[cfg(test)]
mod backlog;
mod capture;
mod every;
#[cfg(target_os = "freebsd")]
#[path = "freebsd.rs"]
mod host;
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod host;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod host;
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
mod image;
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod job;
mod options;
mod selectors;
mod variants;
mod words;

use bu_case::{json::Json, Case, Fixture, Stdout, Suite};
#[cfg(target_os = "linux")]
use bu_harness::terminal;
use bu_harness::{
    compare, daemon, process_fixture,
    scratch::{self, remove_scratch, Scratch, SCRATCH_LIMIT},
};
use bu_fixture::peer;
use bu_sys::{process, signal};
use std::{
    env,
    ffi::OsString,
    fs::{self, DirBuilder, File},
    io::{self, Seek, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{symlink, DirBuilderExt, PermissionsExt},
        process::{CommandExt, ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    time::Instant,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

trait Operation<T> {
    fn op(self, name: &str) -> io::Result<T>;
}
impl<T> Operation<T> for io::Result<T> {
    fn op(self, name: &str) -> io::Result<T> {
        self.map_err(|e| io::Error::new(e.kind(), format!("{name}: {e}")))
    }
}

enum Outcome {
    Pass,
    Fail(String),
    Unsupported(Reason),
    RefusedName,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Reason {
    Privileged,
    Keyboard,
    Clock,
    Console,
    MissingFacility,
}

impl Reason {
    fn parse(name: &str) -> Option<Self> {
        [
            Self::Privileged,
            Self::Keyboard,
            Self::Clock,
            Self::Console,
            Self::MissingFacility,
        ]
        .into_iter()
        .find(|reason| reason.as_str() == name)
    }

    fn as_str(&self) -> &'static str {
        match self {
            Self::Privileged => "privileged",
            Self::Keyboard => "keyboard",
            Self::Clock => "clock",
            Self::Console => "console",
            Self::MissingFacility => "host lacks the facility",
        }
    }
}

// The child of a recorder, of screen, or of tmux, uses the host shell and its own nested PTY.
// Only the explicit SHELL fixture selects this profile. A SHELL that is not
// there still needs the terminal, and the search in PATH that follows it.
fn recorder_shell(program: &str, case: &Case) -> bool {
    matches!(program, "screen" | "script" | "scriptlive" | "tmux")
        && (case.id == "default-shell"
            || case.env.get("SHELL").is_some_and(|shell| {
                shell == "/bin/sh"
                    || shell == "nosuchsh"
                    || shell.as_bytes().starts_with(b"/nonexistent/")
            }))
}

/// The cases of vi whose windows run a program in a terminal that vi opens.
fn window_terminal(program: &str, case: &Case) -> bool {
    program == "vi" && case.id.starts_with("terminals-")
}

fn identity(program: &str) -> bool {
    matches!(program, "whoami" | "groups" | "id" | "logname")
}

// xargs also defaults to echo when the command is omitted. Shell builtins
// and arbitrary operands in other suites do not require a PATH helper.
fn needs_echo(program: &str, case: &Case) -> bool {
    program == "xargs"
        || matches!(
            program,
            "chrt"
                | "enosys"
                | "find"
                | "flock"
                | "nice"
                | "nohup"
                | "pipesz"
                | "prlimit"
                | "setpgid"
                | "setarch"
                | "setsid"
                | "stdbuf"
                | "taskset"
                | "timeout"
                | "unshare"
                | "watch"
        ) && case.argv.iter().any(|arg| arg == "echo")
}

/// Where the build put a helper: beside the command, and an example in the folder for those.
fn beside(binary: &Path, helper: &str) -> PathBuf {
    match helper {
        "calls" => binary.with_file_name("examples").join(helper),
        _ => binary.with_file_name(helper),
    }
}

// Only fixed sibling names can reach stage(). Some commands are implicit
// in editor input, pager configuration, or a shell script.
fn helpers(program: &str, case: &Case) -> Vec<&'static str> {
    let mut names = Vec::new();
    if needs_echo(program, case) {
        names.push("echo");
    }
    let candidates: &[&str] = match program {
        "env" => &["nice", "nohup"],
        "nice" | "setsid" => &["true", "false", "tty"],
        "timeout" | "taskset" | "flock" | "xargs" => &["true", "false"],
        "time" => &["true", "false", "sleep"],
        "fd" => &["echo", "false", "printf"],
        // What --pre names in place of a converter.
        "rg" => &["cat"],
        "chroot" => &["id", "pwd", "touch"],
        // choom runs a command that reads its own adjustment back.
        "choom" => &["cat"],
        // setarch runs a command that reads its own persona back.
        "setarch" => &["cat", "true"],
        // The programs of enosys show which call failed.
        "enosys" => &["false", "uname"],
        "stdbuf" => &["printenv"],
        // An example of bu-sys that makes the system calls of its arguments. It is only for Linux.
        "strace" if cfg!(target_os = "linux") => &["calls"],
        _ => &[],
    };
    if matches!(program, "bash" | "dash" | "psh") {
        // Scripts name these in their input, not in argv.
        names.extend(["cat", "env", "kill", "sleep"]);
    }
    if program == "dash" {
        names.extend([
            "chmod", "cut", "echo", "false", "grep", "head", "ln", "ls", "mkdir", "mkfifo", "od", "printf", "pwd", "rm",
            "sed", "sort", "tail", "touch", "true", "wc",
        ]);
    }
    if matches!(program, "screen" | "tmux") {
        // The programs in their windows.
        names.extend(["cat", "seq", "sleep", "stty"]);
        if program == "screen" {
            names.extend(["dd", "tty"]);
        }
    }
    if program == "rsync" && path_shell(program, case) {
        // The script that stands for a daemon.
        names.extend(["cat", "dd"]);
    }
    if program == "rsync-ssl" {
        names.extend(["rsync", "cat", "dd"]);
    }
    if program == "make" {
        // What the recipes run. The scripts of the cases also run make itself, by its name.
        names.extend([
            "ar", "cat", "chmod", "cmp", "cp", "cut", "echo", "env", "false", "grep", "head", "kill", "ln", "ls", "mkdir",
            "mv", "od", "printf", "pwd", "rm", "sed", "sleep", "sort", "tail", "test", "touch", "tr", "true",
        ]);
    }
    if program == "bsh" {
        names.extend(["bash", "cat", "echo", "env", "false", "head", "kill", "mkdir", "printf", "pwd", "sleep", "sort", "true", "wc"]);
    }
    for &name in candidates {
        if case.argv.iter().any(|arg| arg == name) {
            names.push(name);
        }
    }
    match (program, case.id.as_str()) {
        ("inetd", "dispatch") | ("socat", "exec" | "exec-pipes" | "exec-numbers" | "system-nofork") => {
            names.push("cat");
        }
        ("socat", "system-stop" | "system-second") => names.push("sleep"),
        // The commands of the archives that shar made for the fixtures.
        ("unshar", _) => names.extend([
            "chmod", "gzip", "md5sum", "mkdir", "sed", "touch", "uudecode", "wc",
        ]),
        ("bash", "complete-menu") => names.push("mkdir"),
        ("bsh", "fifo-order" | "history-pipe" | "lines-jobs") => names.push("mkfifo"),
        ("bsh", "history-pipe-later") => names.extend(["mkfifo", "rm"]),
        ("bash", "directory-gone") => names.extend(["mkdir", "rmdir"]),
        ("bash", "hash-current-folder") => names.extend(["chmod", "mkdir"]),
        ("bash", "commands-interrupted" | "interrupted-actions" | "pipe-ends") => names.push("mkfifo"),
        ("bash", "err-in-background-assignments") => names.extend(["false", "printenv"]),
        ("dash", "jobs-interrupted") => names.push("tr"),
        ("bash", "programs-in-place") => names.extend(["false", "true"]),
        ("bash", "editor-specials" | "prompt-reads" | "search-turns" | "terminal-without-size") => {
            names.push("stty");
        }
        ("chroot", "shell") => names.push("psh"),
        ("tmux", id) if id.starts_with("control") => names.extend(["grep", "mkfifo", "sed", "sort"]),
        ("tmux", "access") => names.extend(["grep", "sed"]),
        ("tmux", "capture-pending") => names.extend(["grep", "rm"]),
        ("tmux", "logs") => names.extend(["grep", "ls", "mkdir", "rm", "sed", "sort", "wc"]),
        ("ssh-agent", "keys" | "limits" | "remove" | "security-keys") => names.push("ssh-add"),
        ("gpg-agent", _) if starts_shell(program, case) => names.extend(["gpg-connect-agent", "ssh-add"]),
        ("gpg-connect-agent", _) if starts_shell(program, case) => names.push("gpg-agent"),
        ("scp", "here") => names.push("cp"),
        ("ed", "shell") | ("tar", "command" | "child-ignore" | "child-reset") => names.push("cat"),
        ("sed", "mode" | "permissions") => names.push("stat"),
        ("tar", "check-link") => names.push("ln"),
        ("tar", "filter") => names.push("gzip"),
        ("tar", "lzop") => names.push("lzop"),
        ("split", "filter" | "verbose-filter") => names.push("cat"),
        ("diff3" | "sdiff", id) if id.starts_with("program") => {
            names.extend(["diff", "echo", "false", "true"]);
        }
        // The editor that these cases name in EDITOR.
        ("sdiff", "edit-added" | "edit-both-headers") => names.push("true"),
        ("sdiff", "editor-fails") => names.push("false"),
        ("zcmp" | "bzcmp" | "xzcmp" | "lzcmp", _) => names.push("cmp"),
        ("zdiff" | "bzdiff" | "xzdiff" | "lzdiff", _) => names.push("diff"),
        ("zstdless", _) => names.extend(["less", "zstd"]),
        (
            "zstdgrep" | "zgrep" | "zegrep" | "zfgrep" | "bzgrep" | "bzegrep" | "bzfgrep" | "xzgrep"
            | "xzegrep" | "xzfgrep" | "lzgrep" | "lzegrep" | "lzfgrep",
            _,
        )
        | ("zmore", "pager")
        | ("xzmore" | "lzmore", "pager" | "pager-status") => names.push("grep"),
        ("zless", _) => names.extend(["less", "gzip"]),
        ("xzless" | "lzless", _) => names.extend(["less", "xz"]),
        ("zmore" | "xzmore" | "lzmore", _) => names.push("more"),
        ("psh", id) if id.starts_with("more-") => names.push("more"),
        ("psh", "editor" | "completion") => names.push("stty"),
        ("man", "pager") => names.push("head"),
        ("man", id) if id.starts_with("less") => names.push("less"),
        ("less", "search-in-running-pipe") => names.extend(["seq", "sleep"]),
        ("flock", "wait") => names.extend(["echo", "sleep"]),
        ("wget", "site-askpass") => names.push("echo"),
        ("vi", "filter-lines" | "lisp-reindent") | ("ex", "filter") => names.push("tr"),
        ("vi", "jobs-split") => names.push("printf"),
        ("vi", id) if id.starts_with("jobs-") || id.starts_with("terminals-") => names.extend(["cat", "sleep"]),
        // What stands for sendmail prints the message.
        ("mail", "send-letter") => names.extend(["cat", "tr"]),
        ("mail", id) if id.starts_with("shell") || id.starts_with("send") || id.starts_with("reply") => names.push("cat"),
        // What --strip-program names in place of strip.
        ("install", "strip") => names.push("cat"),
        ("install", "strip-fails") => names.push("false"),
        ("watch", "change" | "diff") => names.push("touch"),
        ("watch", "key-interrupt" | "key-quit" | "key-suspend" | "key-terminate") => {
            names.push("cat")
        }
        _ => (),
    }
    names
}

/// The cases of gpg-agent run a script with an agent, and those of gpg-connect-agent start an agent
/// from PATH.
fn starts_shell(program: &str, case: &Case) -> bool {
    matches!(program, "gpg-agent" | "gpg-connect-agent") && case.argv.iter().any(|arg| arg == "/bin/sh")
}

/// These cases look for the process that holds a bound UDP socket. On macOS the
/// runner is that process. On Linux a command cannot read the descriptors of a
/// process outside its Landlock domain, so there a worker inside it takes a copy
/// of the socket.
#[cfg(target_os = "linux")]
fn holds_socket(program: &str, id: &str) -> bool {
    matches!(
        (program, id),
        ("fuser", "closed-stdout") | ("lsof", "bound")
    )
}

/// Raise the runner to a nice value counted from 0. nice(1) counts from its
/// caller's own value, which zsh sets to 5 for a background job. A runner that is
/// already nicer stays as it is.
fn renice_to(value: &str) -> Result<()> {
    let wanted: i32 = value.parse()?;
    if !(0..=19).contains(&wanted) {
        return Err("--nice takes a value from 0 to 19".into());
    }
    if host::priority().op("getpriority")?.0 < wanted {
        process::setpriority(process::Scope::Process, 0, wanted).op("setpriority")?;
    }
    Ok(())
}

/// snice's change case sets a worker to nice 18. An ordinary account can only
/// raise a nice value, and the workers inherit the runner's.
fn room_to_renice(program: &str, id: &str, inherited: i32) -> std::result::Result<(), String> {
    if (program, id) == ("snice", "change") && inherited >= SNICE_CHANGE {
        return Err(format!(
            "this case raises a worker to nice {SNICE_CHANGE}, and the runner has a nice value of \
             {inherited}: start breplay below {SNICE_CHANGE}, with --nice 15 in place of nice -n 15, \
             which adds to the caller's own value"
        ));
    }
    Ok(())
}
const SNICE_CHANGE: i32 = 18;

fn path_shell(program: &str, case: &Case) -> bool {
    matches!(program, "timeout" | "nohup") && case.argv.iter().any(|a| a == "sh")
        // The cases run sh for what it says, and the sessions start in it.
        || program == "bsh"
        || window_terminal(program, case)
        // The scripts that stand for ssh and for a daemon, and start the other end from PATH.
        || matches!(program, "rsync" | "rsync-ssl")
            && (case.argv.iter().any(|a| a.as_bytes().starts_with(b"sh ")) || case.env.contains_key("RSYNC_CONNECT_PROG"))
        || matches!(
            (program, case.id.as_str()),
            ("vi", "filter-lines" | "lisp-reindent")
                | ("ex", "filter" | "list-edits" | "name-changes" | "shell-names")
                | ("ex", "binary-reload" | "filter-empty" | "filter-nothing")
                | ("nano", "speller" | "speller-own" | "linter" | "linter-modified" | "linter-quiet")
                | ("script" | "scriptlive", "shell-by-name")
        )
}

fn shell(program: &str, case: &Case) -> bool {
    recorder_shell(program, case)
        || path_shell(program, case)
        || program == "ssh-agent" && matches!(case.id.as_str(), "keys" | "limits" | "remove" | "security-keys")
        || starts_shell(program, case)
        || match program {
            "tar" => matches!(
                case.id.as_str(),
                "filter"
                    | "command"
                    | "command-bytes"
                    | "volume-script"
                    | "volume-info"
                    | "volume-stop"
                    | "child-ignore"
                    | "child-reset"
                    | "action-exec"
                    | "append-checkpoints"
                    | "check-link"
                    | "sparse"
            ),
            "dc" | "m4" => case.id == "shell",
            "ncdu" => case.id.starts_with("shell"),
            // Recipes are for a shell.
            "make" => true,
            "psh" => case.id == "more-shell",
            "ftp" => case.id == "alone",
            "ed" => matches!(
                case.id.as_str(),
                "shell"
                    | "read-command"
                    | "shell-file-name"
                    | "names-over-two-lines"
                    | "shell-reads-the-script"
            ),
            "gawk" => matches!(
                case.id.as_str(),
                "shell" | "shell-name" | "environment-for-children" | "environment-removed"
                    | "environment-blank" | "environment-default-path" | "environment-copied-path"
                    | "reader-gone" | "signal-status" | "status-traditional" | "status-posix"
                    | "lint-files" | "left-open-at-end" | "module-revoutput"
                    | "module-revtwoway" | "debug-restart"
            ),
            // A command that takes the trace.
            "strace" => case.argv.iter().any(|a| a.as_bytes().starts_with(b"|")),
            "top" => case.id == "inspect-shell",
            // The man of the fixture.
            "info" => case.id.starts_with("pages"),
            "run-parts" => matches!(
                case.id.as_str(),
                "report" | "last-status" | "report-failures" | "signal-last" | "standard-names"
            ),
            "cron" | "crond" => case.id == "startup",
            "watchdog" => matches!(case.id.as_str(), "retry" | "repair" | "late" | "stop"),
            "crontab" => case.id == "edit",
            // The jobs, what stands for sendmail, and the commands that someone types.
            "atd" => case.id.starts_with("run"),
            "mail" => case.id.starts_with("shell") || case.id.starts_with("send") || case.id.starts_with("reply"),
            // Match exec and ProxyCommand.
            "ssh" => matches!(case.id.as_str(), "settings-run" | "proxy-ended"),
            "nano" => matches!(case.id.as_str(), "backupdir" | "locking"),
            "anacron" => matches!(case.id.as_str(), "run" | "serial"),
            "sed" => matches!(case.id.as_str(), "mode" | "permissions" | "shell" | "shell-last-line"),
            "socat" => case.id.starts_with("system") || case.id.starts_with("shell"),
            "split" => case
                .argv
                .iter()
                .any(|a| a.as_bytes().starts_with(b"--filter=")),
            "zless" | "zstdless" | "xzless" | "lzless" => true,
            "unshar" => true,
            "dialog" => case.argv.iter().any(|a| a == "--prgbox"),
            // The scripts of a configuration file.
            "logrotate" => matches!(case.id.as_str(), "scripts" | "shared" | "script-fails"),
            // Hooks, and programs that stand for a web server.
            "waxseal" => ["acme-renew-hook", "acme-manual", "acme-nginx", "acme-apache"]
                .iter()
                .any(|own| case.id.starts_with(own)),
            // The fixture editors are shell scripts.
            "vipw" | "vigr" => true,
            "env" | "logsave" | "xargs" | "start-stop-daemon" => case.argv.iter().any(|a| a == "/bin/sh"),
            // The preprocessor, and the commands that someone types.
            "less" => {
                case.env.contains_key("LESSOPEN")
                    && !case.env.contains_key("LESSSECURE")
                    && !case.argv.iter().any(|a| a == "-L")
                    || matches!(
                        case.id.as_str(),
                        "shell"
                            | "shell-quiet"
                            | "pipe-marks"
                            | "edit"
                            | "edit-form"
                            | "history-file"
                            | "secure-allow"
                    )
                    // What says how to open a link.
                    || case.env.keys().any(|name| name.starts_with("LESS_OSC8_"))
            }
            "flock" => case.argv.iter().any(|a| a == "-c"),
            "zip" => case.argv.iter().any(|a| a == "-TT"),
            "watch" => !matches!(case.id.as_str(), "direct" | "invalid"),
            // Scripts of the fixture stand for ssh, tar, and tmux, which the completion asks.
            "bash" => matches!(case.id.as_str(), "words-hosts" | "words-of-files" | "words-options"),
            _ => false,
        }
}

fn private_target(program: &str, case: &Case) -> bool {
    if program == "renice" {
        return case.argv == ["-n", "4", "-p", "{pid}"]
            || case.argv == ["--relative", "2", "{peer_pid}"];
    }
    if program != "kill" {
        return false;
    }
    let args: Vec<_> = case.argv.iter().map(|a| a.as_bytes()).collect();
    matches!(
        args.as_slice(),
        [b"-s", b"0", b"{pid}"] | [b"-9", b"{pid}"] | [b"{pid}", b"-KILL"] | [b"-sKILL", b"{pid}"]
    )
}

/// The shadow and adduser tools, whose suites work on an account tree under
/// `-P`/`--prefix` or `-R`/`--root` (gpasswd: `-Q`).
const ACCOUNT_TOOLS: &[&str] = &[
    "passwd", "chpasswd", "useradd", "usermod", "userdel", "groupadd", "groupmod", "groupdel",
    "gpasswd", "chage", "chfn", "chsh", "grpck", "pwck", "vipw", "vigr", "adduser", "deluser",
    "addgroup", "delgroup",
];

// A suite's hosts.tsv gives the reason. The checks below also keep a case
// that needs the guest from running when its suite has no declaration.
fn unsupported(program: &str, case: &Case, variant: &variants::Variant<'_>) -> Option<Reason> {
    if variant.unsupported.is_some() {
        return variant.unsupported;
    }
    #[cfg(target_os = "linux")]
    if host::lacks(program, case) {
        return Some(Reason::MissingFacility);
    }
    // A container has no right to the clocks, so a captured case needs none.
    if matches!(program, "adjtimex" | "hwclock") && case.source == "manual" {
        return Some(Reason::Clock);
    }
    if case.env.contains_key("BTEST_KEYBOARD") {
        return Some(Reason::Keyboard);
    }
    if case.env.contains_key("BTEST_CONSOLE") || case.env.contains_key("BTEST_VT") {
        return Some(Reason::Console);
    }
    if case.env.contains_key("BTEST_ROOT") && !variant.unprivileged {
        return Some(Reason::Privileged);
    }
    let selector = case.env.contains_key("BTEST_PROCESS") && selectors::allowed(program, case);
    for key in case.env.keys() {
        if selector
            && matches!(
                key.as_str(),
                "BTEST_PROCESS" | "BTEST_EXIT_ON" | "BTEST_STDOUT_LINES"
            )
            || key == "BTEST_PROCESS" && private_target(program, case)
            || variant.unprivileged
                && matches!(
                    key.as_str(),
                    "BTEST_ROOT" | "BTEST_HOST_INITIAL" | "BTEST_UNPRIVILEGED"
                )
        {
            continue;
        }
        if key.starts_with("BTEST_") && !matches!(key.as_str(), "BTEST_TERMINAL" | "BTEST_TIME") {
            return Some(Reason::MissingFacility);
        }
    }
    if identity(program)
        && program != "logname"
        && case.argv.is_empty()
        && variant.account.is_none()
        || !selector
            && matches!(program, "whoami" | "groups" | "id" | "pgrep" | "killall")
            && case.argv.iter().any(|s| s == "btest")
    {
        return Some(Reason::MissingFacility);
    }
    // resize consults the shell name for syntax only. Its sandbox keeps
    // the ordinary command profile, without the recorder's exec grant.
    let environment = case.env.iter().filter_map(|(key, value)| {
        let shell = key == "SHELL"
            && value == "/bin/sh"
            && matches!(program, "screen" | "script" | "scriptlive" | "tmux" | "resize" | "socat");
        // which checks executable metadata without launching the result, and cron gives its
        // jobs the search path.
        let lookup = key == "PATH"
            && (program == "which" && value == ".:/bin"
                || program == "cron" && value == "/bin:/usr/bin");
        // An absolute name for the case's own directory, for settings that take no other.
        let own = cfg!(target_os = "linux") && value.as_bytes().starts_with(b"/proc/self/cwd/");
        (!shell && !lookup && !own).then_some(value)
    });
    let args = case.argv.iter().filter(|arg| {
        // mktemp rejects an absolute template with --tmpdir before creation.
        if program == "mktemp"
            && case.id == "absolute"
            && case.argv == ["--tmpdir=d", "/tmp/abcXXX"]
        {
            return false;
        }
        #[cfg(target_os = "linux")]
        if matches!(
            (program, case.id.as_str(), arg.as_bytes()),
            ("find", "selfstatus", b"/proc/self/status")
                | ("find", "proc-status", b"/proc")
                | ("stat", "procfs", b"/proc")
                | (
                    "ls",
                    "proc-self-fd" | "fd-color" | "fd-classify" | "fd-recursive",
                    b"/proc/self/fd"
                )
                | (
                    "choom",
                    "run" | "run-long" | "run-zero" | "out-of-range",
                    b"/proc/self/oom_score_adj"
                )
                | ("setarch", _, b"/proc/self/personality")
        ) {
            return false;
        }
        !(matches!(program, "env" | "logsave" | "xargs" | "which" | "start-stop-daemon" | "ssh-agent" | "gpg-agent" | "gpg-connect-agent") && *arg == "/bin/sh"
            || program == "flock" && *arg == "/proc/self/exe"
            // findmnt only looks these names up. The table is the case's own.
            || program == "findmnt" && matches!(arg.as_bytes(), b"/usr" | b"/usr/share"))
    });
    // An account tool given a root directory reads its path arguments (homes,
    // shells, skeletons) inside that tree, not on the host.
    let rooted = ACCOUNT_TOOLS.contains(&program)
        && case.argv.iter().any(|a| {
            let a = a.as_bytes();
            matches!(a, b"-P" | b"-R" | b"-Q" | b"--prefix" | b"--root")
                || a.starts_with(b"--prefix=")
                || a.starts_with(b"--root=")
        });
    let args = args.filter(|_| !rooted);
    for arg in args.chain(environment) {
        let bytes = arg.as_bytes();
        for value in bytes.split(|&b| b == b'=' || b == b':') {
            let at =
                |p: &[u8]| value == p || value.strip_prefix(p).is_some_and(|v| v.starts_with(b"/"));
            if at(b"/dev/console") || at(b"/dev/tty0") {
                return Some(Reason::Console);
            }
            if [
                b"/var".as_slice(),
                b"/run",
                b"/root",
                b"/opt/breenix",
                b"/home",
                b"/proc",
                b"/sys",
                b"/etc",
                b"/bin",
                b"/usr",
                b"/tmp",
            ]
            .into_iter()
            .any(at)
            {
                return Some(Reason::MissingFacility);
            }
        }
    }
    None
}

#[test]
fn fixture_reasons() {
    let suite = Suite::parse(r#"{"format":1,"program":"hwclock","binary":"hwclock","cases":[{"id":"clock","source":"manual","argv":[],"env":{"BTEST_ROOT":"1"}}]}"#).unwrap();
    assert_eq!(
        unsupported("hwclock", &suite.cases[0], &Default::default())
            .unwrap()
            .as_str(),
        "clock"
    );
}

/// A privileged suite's BTEST_UNPRIVILEGED case runs as an ordinary account
/// on the guest, so an unprivileged host declared in hosts.tsv runs it too.
#[test]
fn unprivileged_case_of_a_privileged_suite() {
    let suite = Suite::parse(r#"{"format":1,"program":"su","binary":"su","cases":[{"id":"caller","source":"manual","argv":[],"env":{"BTEST_ROOT":"1","BTEST_UNPRIVILEGED":"1"}}]}"#).unwrap();
    let mut variant = variants::Variant::default();
    assert_eq!(
        unsupported("su", &suite.cases[0], &variant).unwrap().as_str(),
        "privileged"
    );
    variant.unprivileged = true;
    assert_eq!(unsupported("su", &suite.cases[0], &variant), None);
}

#[test]
fn replay_resize_shell_is_data_only() {
    let mut suite =
        Suite::parse(include_str!("../../../userland/resize/suite/manifest.json")).unwrap();
    let case = &mut suite.cases[0];
    assert_eq!(unsupported("resize", case, &Default::default()), None);
    assert!(!recorder_shell("resize", case));
    case.env.insert("SHELL".into(), "/bin/other".into());
    assert!(unsupported("resize", case, &Default::default()).is_some());
    case.env.insert("SHELL".into(), "/bin/sh".into());
    case.argv.push("/bin/sh".into());
    assert!(unsupported("resize", case, &Default::default()).is_some());
}

#[test]
fn recorder_shell_fixture() {
    let mut suite = Suite::parse(r#"{"format":1,"program":"script","binary":"script","cases":[{"id":"shell","source":"gnu","argv":[],"env":{"SHELL":"/bin/sh"}}]}"#).unwrap();
    let case = &mut suite.cases[0];
    assert_eq!(unsupported("script", case, &Default::default()), None);
    assert!(unsupported("other", case, &Default::default()).is_some());
    case.argv.push("/bin/sh".into());
    assert!(unsupported("script", case, &Default::default()).is_some());
    case.argv.clear();
    case.env.insert("SHELL".into(), "/bin/other".into());
    assert!(unsupported("script", case, &Default::default()).is_some());
}

// POSIX exec keeps ignored signals ignored and the signal mask in place.
// Under nohup or a background shell, a case would inherit both and survive
// the signal it expects. The captures started with default actions.
fn command(
    binary: &Path,
    dir: &Path,
    case: &Case,
    program: &str,
    slave: Option<&File>,
) -> io::Result<Command> {
    let mut cmd = host::command(binary, dir, case, program, slave)?;
    let signals = bu_sys::screen::signal_mask().op("list signals")?;
    // FreeBSD signal(3) assigns 32 to SIGTHR, which sigaction rejects.
    #[cfg(target_os = "freebsd")]
    let signals = signals & !signal::sigmask(32);
    // SAFETY: only signal system calls and stack storage before exec.
    unsafe {
        cmd.pre_exec(move || {
            for n in 1..=64 {
                if signals & signal::sigmask(n) != 0
                    && !matches!(n, signal::SIGKILL | signal::SIGSTOP)
                {
                    signal::sigaction(n, Some(&signal::Sigaction::default_action()), None)?;
                }
            }
            signal::SignalSet::default().restore()
        });
    }
    Ok(cmd)
}

// A private cat blocks on our pipe in its own restricted session. Its PID
// stays reserved until we reap it, even if the command sends SIGKILL.
struct Target {
    child: Child,
    signal: Option<i32>,
}

impl Target {
    fn start(binary: &Path, dir: &Path, case: &Case) -> Result<Option<Self>> {
        let Some(mode) = case.env.get("BTEST_PROCESS") else {
            return Ok(None);
        };
        let signal = match mode.as_bytes() {
            b"alive" => None,
            b"9" => Some(9),
            _ => return Err("invalid process fixture".into()),
        };
        let child = command(&binary.with_file_name("cat"), dir, case, "cat", None)
            .op("prepare process fixture")?
            .current_dir(dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .op("spawn process fixture")?;
        Ok(Some(Self { child, signal }))
    }

    fn finish(mut self) -> Result<()> {
        if self.signal.is_none() && self.child.try_wait().op("poll process fixture")?.is_some() {
            return Err("process fixture exited before the probe completed".into());
        }
        // wait closes stdin. An unsignalled cat exits normally on EOF,
        // so a missed signal fails without a timeout or cleanup signal.
        let status = self.child.wait().op("reap process fixture")?;
        if self
            .signal
            .map_or(!status.success(), |s| status.signal() != Some(s))
        {
            return Err(format!("unexpected process fixture status: {status}").into());
        }
        Ok(())
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn run_case(
    suite: &Path,
    program: &str,
    binary: &Path,
    budget: &Scratch<'_>,
    case: &Case,
    variant: variants::Variant<'_>,
    deadline: Instant,
) -> Result<Outcome> {
    let start = Instant::now();
    if start >= deadline {
        return Err("timed out before setup".into());
    }
    room_to_renice(program, &case.id, host::priority().op("getpriority")?.0)?;
    let dir = budget.dir;
    let mut goldens = variant
        .goldens(suite, case)
        .map_err(|e| format!("load goldens: {e}"))?;
    if matches!(program, "ping" | "traceroute") && case.id == "gateway" {
        compare::gateway(&mut goldens.out, std::net::Ipv4Addr::LOCALHOST);
    }
    DirBuilder::new()
        .mode(0o700)
        .create(dir)
        .op("create case directory")?;
    if bu_sys::user_ids().1 == 0 {
        // A case that gives up root still starts and writes there.
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).op("open case directory")?;
    }
    // On macOS and FreeBSD a file takes the group of its directory, which for a
    // directory in /tmp is not the caller's. test -G and the set-group-ID bit
    // need the caller's group.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    std::os::unix::fs::chown(dir, None, Some(bu_sys::effective_gid()))
        .op("set case directory group")?;
    if let Some(name) = &case.fixture {
        let spec = fs::read_to_string(suite.join("fixtures").join(format!("{name}.json")))
            .op("read fixture")?;
        let fixture = Fixture::parse(&spec)?;
        // Each host applies the process mask to symlinks. The single-threaded
        // runner stages fixtures in a private directory with explicit modes.
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        let mask = bu_sys::replace_umask(0);
        let result = fixture.materialize(dir);
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        bu_sys::replace_umask(mask);
        if let Err(e) = result {
            if e.kind() == io::ErrorKind::InvalidFilename || host::invalid_name(&e) {
                return variant.refused_name();
            }
            return Err(format!("fixture {name}: {e}").into());
        }
    }
    if !variant.names_supported(dir)? {
        return variant.refused_name();
    }
    let input = suite.join("inputs").join(format!("{}.in", case.input_id()));
    let command_start = Instant::now();
    // The command's sandbox can name the terminal, so open it first.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let terminal = match case.script {
        Some(_) => Some(host::pair(false).op("open PTY")?),
        None => None,
    };
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let slave = terminal.as_ref().map(|(_, slave)| slave);
    #[cfg(target_os = "linux")]
    let slave = None;
    // Open the worker image before entering the case's Landlock domain.
    let image = (case.env.contains_key("BTEST_PROCESS") && selectors::allowed(program, case))
        .then(|| File::open(env::current_exe()?))
        .transpose()?;
    #[cfg(target_os = "linux")]
    let holder_image = holds_socket(program, &case.id)
        .then(|| File::open(env::current_exe()?))
        .transpose()?;
    // The input too, which is outside of the domain.
    let opened = match File::open(&input) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        file => Some(file.op("open case input")?),
    };
    let mut cmd = command(binary, dir, case, program, slave).op("prepare case command")?;
    let io_start = Instant::now();
    cmd.current_dir(dir).env_clear();
    // Spill files belong under the case's write policy and scratch budget.
    // env prints its inherited environment, which has no TMPDIR in capture.
    if program != "env" {
        cmd.env("TMPDIR", dir);
    }
    // This PAX fixture streams to stdout and serializes the capture's
    // /tmp in the header. On macOS, temp_dir() without TMPDIR selects
    // a per-account directory instead.
    if program == "tar" && case.id == "volume" {
        #[cfg(target_os = "macos")]
        cmd.env("TMPDIR", "/tmp");
        #[cfg(not(target_os = "macos"))]
        cmd.env_remove("TMPDIR");
    }
    // The golden has psh's prompts. psh is /bin/sh on the guest, where the case
    // leaves SHELL unset, but a host's own /bin/sh writes others.
    if program == "chroot" && case.id == "shell" {
        cmd.env("SHELL", binary.with_file_name("psh"));
    }
    // The refused address is no name to look up, but the host's own resolver asks for it. The
    // name server of a virtual machine can leave a name without a dot unanswered, for 30 seconds.
    if cfg!(target_os = "freebsd") && program == "tftpd" {
        cmd.env("RES_OPTIONS", "timeout:1 attempts:1");
    }
    // Let which use its documented default search path when PATH is absent.
    if program != "which" {
        cmd.env("PATH", binary.parent().unwrap());
    }
    cmd.env("HOME", dir)
        .env("TZ", "UTC")
        .env("LC_ALL", "C.UTF-8")
        .envs(case.env.iter().filter(|(k, _)| !k.starts_with("BTEST_")))
        .stderr(Stdio::piped());
    let raw = case.env.contains_key("BTEST_TERMINAL");
    if raw {
        if matches!(case.stdout, Stdout::Closed) {
            return Err("terminal requires open stdout".into());
        }
        cmd.env("TERM", "xterm");
    }
    let mut bytes = None;
    if let Some(fuzz) = &case.fuzz {
        let path = dir.join(".btest-input");
        let mut file = File::create_new(&path).op("create scratch file")?;
        fs::remove_file(path).op("unlink scratch file")?;
        file.write_all(&fuzz.input(&input)?)
            .op("write fuzz input")?;
        file.rewind().op("rewind scratch file")?;
        cmd.stdin(file);
    } else if raw || case.script.is_some() {
        if let Some(mut file) = opened {
            let data = bytes.insert(Vec::new());
            io::Read::read_to_end(&mut file, data).op("read case input")?;
        }
    } else if let Some(file) = opened {
        cmd.stdin(file);
    } else {
        cmd.stdin(Stdio::null());
    }
    cmd.stdout(match case.stdout {
        Stdout::Closed => unwritable_stdout().op("prepare closed stdout")?,
        _ => Stdio::piped(),
    });
    // FreeBSD flock(2) needs a lockable descriptor. Preserve the
    // stdout comparison by capturing the bytes in an unlinked file.
    #[cfg(target_os = "freebsd")]
    let descriptor = if program == "flock" && case.id == "descriptor" {
        let path = dir.join(".stdout");
        let file = File::create_new(&path).op("create scratch file")?;
        fs::remove_file(path).op("unlink scratch file")?;
        cmd.stdout(file.try_clone().op("duplicate flock stdout")?);
        Some(file)
    } else {
        None
    };
    budget.check()?;
    let mut tree = None;
    let mut login = Vec::new();
    let mut target = None;
    if let Some(image) = image {
        let workers =
            process_fixture::Tree::start(case, dir, image).op("start selector workers")?;
        login = selectors::localize(program, case, &mut goldens)?;
        goldens.out = workers.expand(&goldens.out);
        goldens.err = workers.expand(&goldens.err);
        tree = Some(workers);
    } else {
        target = Target::start(binary, dir, case)?;
    }
    #[cfg(target_os = "macos")]
    if let Some(group) = tree
        .as_ref()
        .map(|workers| workers.group())
        .or(target.as_ref().map(|target| target.child.id()))
    {
        host::join(&mut cmd, group);
    }
    let mut absolute = None;
    if program == "renice" && goldens.status == "0" && !goldens.out.is_empty() {
        // The target is one child, or the 0 that setpriority(2) reads as the
        // caller's own group or user. Translate the baseline of 0 before
        // launch, keeping the relative operand and absolute semantics.
        let relative = case.argv[0] == "--relative";
        let delta: i32 = case.argv[1].to_str().ok_or("invalid priority")?.parse()?;
        let token = case.argv.last().and_then(|a| a.to_str()).unwrap();
        let (id, kind) = match &target {
            Some(target) => (target.child.id().to_string(), "process ID"),
            None if case.argv[2] == "-g" => ("0".into(), "process group ID"),
            None => ("0".into(), "user ID"),
        };
        let line = |id: &str, old, new| {
            format!("{id} ({kind}) old priority {old}, new priority {new}\n").into_bytes()
        };
        if goldens.out != line(token, 0, delta) {
            return Err("unexpected renice capture".into());
        }
        let (old, maximum) = host::priority().op("getpriority")?;
        let new = (old + delta).min(maximum);
        // The login session can have a lower nice value than the runner, and
        // getpriority(2) reports the lowest in the account.
        let shown = if kind == "user ID" {
            process::getpriority(process::Scope::User, 0).op("getpriority")?
        } else {
            old
        };
        goldens.out = line(&id, shown, new);
        if !relative {
            absolute = Some(new.to_string());
        }
    }
    for (index, arg) in variant.args(case).iter().enumerate() {
        if let Some(value) = absolute.as_ref().filter(|_| index == 1) {
            cmd.arg(value);
        } else if let Some(workers) = &tree {
            if arg == "btest" {
                cmd.arg(OsString::from_vec(login.clone()));
            } else {
                cmd.arg(OsString::from_vec(workers.expand(arg.as_bytes())));
            }
        } else if let Some(target) = target
            .as_ref()
            .filter(|_| arg == "{pid}" || arg == "{peer_pid}")
        {
            cmd.arg(target.child.id().to_string());
        } else if cfg!(any(target_os = "macos", target_os = "freebsd"))
            && program == "flock"
            && arg == "/proc/self/exe"
        {
            cmd.arg(binary);
        } else {
            cmd.arg(arg);
        }
    }
    let now = Instant::now();
    if now >= deadline {
        return Err(format!(
            "timed out before spawn (fixtures {:?}, command {:?}, and I/O {:?})",
            command_start - start,
            io_start - command_start,
            now - io_start
        )
        .into());
    }
    #[cfg(target_os = "freebsd")]
    let privileges = host::Privileges::prepare(program, case, dir, binary, &mut cmd)
        .op("give the case its privileges")?;
    let client = daemon::Client::prepare(&mut cmd, program, &case.id)?;
    let peer = peer::Peer::start(program, &case.id)?;
    #[cfg(target_os = "linux")]
    let holder = match holder_image {
        Some(image) => {
            let socket = peer.held().ok_or("the peer holds no socket")?;
            let socket = socket.try_clone().op("duplicate held socket")?;
            Some(process_fixture::Holder::start(dir, image, socket.into()).op("start holder")?)
        }
        None => None,
    };
    let prefix = variant.prefix(case, &goldens.out);
    #[cfg(target_os = "linux")]
    let result = if let Some(script) = &case.script {
        terminal::run(&mut cmd, script, deadline, bytes.as_deref()).op("run Linux PTY script")?
    } else {
        capture::run(
            cmd,
            case,
            (prefix, bytes.as_deref()),
            deadline,
            budget,
            tree.as_mut(),
        )?
    };
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    let result = capture::run(
        cmd,
        terminal,
        case,
        (prefix, bytes.as_deref()),
        deadline,
        budget,
        tree.as_mut(),
    )?;
    #[cfg(target_os = "freebsd")]
    drop(privileges);
    client.finish()?;
    #[cfg(target_os = "linux")]
    if let Some(holder) = holder {
        holder.finish().op("release holder")?;
    }
    if let Err(e) = peer.finish() {
        let (status, out, err) = &result;
        let (out, err) = (out.escape_ascii(), err.escape_ascii());
        return Err(format!("{e} ({status}, stdout \"{out}\", and stderr \"{err}\")").into());
    }
    if let Some(workers) = tree {
        if program == "snice" && case.id == "change" {
            workers.check_nice(SNICE_CHANGE)?;
        }
        workers.finish()?;
    }
    if let Some(target) = target {
        target.finish()?;
    }
    budget.check()?;
    let (status, out, err) = result;
    #[cfg(target_os = "freebsd")]
    let out = if let Some(mut file) = descriptor {
        use std::io::Read;
        file.rewind().op("rewind scratch file")?;
        let mut bytes = Vec::new();
        file.take(bu_case::MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut bytes)
            .op("read flock stdout")?;
        if bytes.len() > bu_case::MAX_OUTPUT {
            return Err("stdout limit exceeded".into());
        }
        bytes
    } else {
        out
    };
    let diff = compare::check(case, binary, dir, goldens, status, &out, &err)?;
    if Instant::now() >= deadline {
        return Err("timed out".into());
    }
    Ok(diff.map_or(Outcome::Pass, Outcome::Fail))
}

/// How long a case may take. A limit that it names itself says something of the command, and stays.
/// The general one is as many times longer as programs want each processor.
fn limit(case: &Case) -> std::time::Duration {
    if case.own_timeout {
        return case.timeout;
    }
    let processors = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let times = bu_sys::load_averages()
        .map_or(1, |[minute, ..]| (minute / processors).ceil().clamp(1.0, 12.0) as u32);
    case.timeout * times
}

fn stage(program: &str, binary: &Path, exe: &Path, installed: bool) -> Result<()> {
    // The guard has Cargo build a program that is missing or older than its source, so it comes before the copy.
    #[cfg(any(target_os = "macos", all(target_os = "freebsd", not(cross_freebsd))))]
    if !installed && !std::process::Command::new("python3")
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../scripts/host_safety.py"
        ))
        .arg("replay")
        .arg(program)
        .arg(binary)
        .arg(binary)
        .status()
        .op("run host safety guard")?
        .success()
    {
        return Err("native host safety check failed".into());
    }
    // No guard is here for Linux, which confines each case.
    #[cfg(target_os = "linux")]
    let _ = installed;
    // Copy without inheriting set-id bits.
    let mut input = File::open(binary).map_err(|e| format!("open {program} executable: {e}"))?;
    let mut output = File::create_new(exe).op("create staged executable")?;
    io::copy(&mut input, &mut output).op("copy executable")?;
    output
        .set_permissions(fs::Permissions::from_mode(0o555))
        .op("chmod staged executable")?;
    drop(output);
    #[cfg(cross_freebsd)]
    if !installed {
        host::verify(program, exe).op("verify staged executable")?;
    }
    Ok(())
}

// renice -u reaches the account's other processes that the caller can see.
// Run it only where the host shows that the suite has the account to itself.
// A user that does not exist has no processes to reach.
fn shared_account(
    program: &str,
    case: &Case,
    private: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let reaches = |w: &[OsString]| (w[0] == "-u" || w[0] == "--user") && w[1] != "no-such-user";
    Ok(program == "renice" && case.argv.windows(2).any(reaches) && !private()?)
}

/// Which cases a runner that is root takes.
#[derive(Clone, Copy, PartialEq)]
enum Rooted {
    No,
    /// chroot's suite, in a container or a jail.
    Contained,
    /// The cases that need root and no others, on a machine that is thrown away afterward.
    Machine,
}

/// The names in a case's arguments that a shell or a command could look up in PATH.
fn named<'a>(case: &'a Case) -> impl Iterator<Item = &'a str> {
    case.argv
        .iter()
        .filter_map(|arg| arg.to_str())
        .flat_map(|arg| arg.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '/')))
        .filter(|word| !word.is_empty() && !word.contains('/') && !word.starts_with('-'))
}

/// Give the machine the name that a case starts with, look at the one it leaves, and put the old
/// one back, as btest's fixture does in the guest.
#[cfg(target_os = "freebsd")]
fn with_name(case: &Case, run: impl FnOnce() -> Result<Outcome>) -> Result<Outcome> {
    use bu_sys::set_hostname;
    let (first, last) = (case.env.get("BTEST_HOST_INITIAL"), case.env.get("BTEST_HOST_EXPECT"));
    if first.is_none() && last.is_none() {
        return run();
    }
    let node = || bu_sys::system_fields().map(|[_, node, ..]| node);
    let before = node().op("read host name")?;
    if let Some(name) = first {
        set_hostname(name.as_bytes()).op("set host name")?;
    }
    let result = run();
    let after = node();
    set_hostname(before.as_bytes()).op("restore host name")?;
    if last.is_some_and(|name| after.as_ref().is_ok_and(|after| after != name)) {
        return Err(format!("the host name after the case: {:?}", after?).into());
    }
    result
}

fn root_suite(suite: &Suite) -> Result<()> {
    if suite.program != "chroot"
        || suite.binary != "chroot"
        || !suite
            .cases
            .iter()
            .all(|case| case.env.get("BTEST_ROOT").is_some_and(|v| v == "1"))
    {
        return Err("root requires the chroot suite with BTEST_ROOT=1 on each case".into());
    }
    Ok(())
}

#[test]
fn root_gate_suite() {
    let mut suite =
        Suite::parse(include_str!("../../../userland/chroot/suite/manifest.json")).unwrap();
    assert!(root_suite(&suite).is_ok());
    suite.program = "renice".into();
    assert!(root_suite(&suite).is_err());
    suite.program = "chroot".into();
    suite.binary = "renice".into();
    assert!(root_suite(&suite).is_err());
    suite.binary = "chroot".into();
    suite.cases[0].env.remove("BTEST_ROOT");
    assert!(root_suite(&suite).is_err());
}

fn replay(
    rooted: Rooted,
    path: &Path,
    suite: Suite,
    installed: bool,
    binary: &Path,
    root: &Path,
    aliases: impl Iterator<Item = OsString>,
) -> Result<(Json, bool)> {
    // man(1) takes what follows a folder named man for the language of a page.
    if suite.program == "man" && root.iter().any(|part| part == "man") {
        let root = root.display();
        return Err(format!("{root}: no folder above the pages of man may be named man").into());
    }
    let mut variants = variants::load(path, &suite)?;
    let answered = variants::answered(&suite, &variants);
    let mut siblings = std::collections::BTreeSet::new();
    let mut sh = false;
    for case in &suite.cases {
        siblings.extend(helpers(&suite.program, case));
        if private_target(&suite.program, case) && case.env.contains_key("BTEST_PROCESS") {
            siblings.insert("cat");
        }
        sh |= path_shell(&suite.program, case);
    }
    let mut spoken = std::collections::BTreeSet::new();
    if rooted == Rooted::Machine {
        sh = true;
        for name in suite.cases.iter().flat_map(named) {
            if name != suite.binary && !siblings.contains(name) && beside(binary, name).is_file() {
                spoken.insert(name);
            }
        }
    }
    // Elsewhere the host safety guard builds them, but not for a folder that was installed.
    if installed || cfg!(any(target_os = "linux", cross_freebsd)) {
        let missing: Vec<_> = siblings.iter().filter(|name| !beside(binary, name).exists()).collect();
        if !missing.is_empty() {
            return Err(format!(
                "{} lacks programs that the suite runs. Build them for the same target and profile:{}",
                binary.parent().unwrap().display(),
                missing.iter().map(|name| match **name {
                    "calls" => " -p bu-sys --example calls".to_string(),
                    _ => format!(" -p {name}"),
                }).collect::<String>()
            )
            .into());
        }
    }
    let bin = root.join("bin");
    fs::create_dir(&bin).op("create staging directory")?;
    let exe = bin.join(&suite.binary);
    stage(&suite.program, binary, &exe, installed)?;
    for name in siblings.into_iter().chain(spoken) {
        stage(name, &beside(binary, name), &bin.join(name), installed)?;
    }
    if sh {
        symlink("/bin/sh", bin.join("sh")).op("link shell")?;
    }
    for alias in aliases {
        if Path::new(&alias).file_name() != Some(alias.as_os_str())
            || alias.as_bytes().contains(&b':')
        {
            return Err("alias must be a file name".into());
        }
        if alias != suite.binary.as_str() {
            fs::hard_link(&exe, bin.join(alias)).op("link alias")?;
        }
    }
    let mut remaining = SCRATCH_LIMIT;
    let mut passed = 0;
    let mut failed = 0;
    let mut skipped = 0;
    let mut refused_names = 0;
    let mut missing_facilities = 0;
    let mut others = 0;
    let mut records = Vec::new();
    let mut passed_ids = std::collections::BTreeSet::new();
    for case in &suite.cases {
        let dir = root.join(format!("case-{}", case.id));
        let budget = Scratch {
            dir: &dir,
            allowance: remaining,
            remaining: remaining.into(),
        };
        let variant = variants.remove(case.id.as_str()).unwrap_or_default();
        let missing_on_host = variant.missing_on_host;
        let shared = shared_account(&suite.program, case, host::private_account)
            .op("list the account's processes")?;
        let reason = if shared {
            Some(Reason::Privileged)
        } else {
            unsupported(&suite.program, case, &variant)
        };
        // The other cases ran for an ordinary account, or this host has no way to run them.
        if rooted == Rooted::Machine && (shared || reason != Some(Reason::Privileged)) {
            others += 1;
            continue;
        }
        let reason = reason.filter(|reason| rooted == Rooted::No || *reason != Reason::Privileged);
        let run_one = |budget: &Scratch<'_>| match reason {
            Some(reason) => Outcome::Unsupported(reason),
            None => {
                let unprivileged = variant.unprivileged;
                let run = || {
                    run_case(
                        path,
                        &suite.program,
                        &exe,
                        budget,
                        case,
                        variant,
                        Instant::now() + limit(case),
                    )
                };
                if unprivileged {
                    let node = || bu_sys::system_fields().map(|[_, node, ..]| node);
                    variants::keep_name(node, run)
                } else {
                    #[cfg(target_os = "freebsd")]
                    let result = match rooted {
                        Rooted::Machine => with_name(case, run),
                        _ => run(),
                    };
                    #[cfg(not(target_os = "freebsd"))]
                    let result = run();
                    result
                }
                .unwrap_or_else(|e| Outcome::Fail(e.to_string()))
            }
        };
        // Landlock restrictions last until thread exit. Keep the next
        // case and the suite's cleanup outside the worker domain.
        #[cfg(target_os = "linux")]
        let (mut outcome, budget) = if host::shared_domain(&suite.program, case) {
            std::thread::scope(|scope| {
                scope
                    .spawn(move || (run_one(&budget), budget))
                    .join()
                    .unwrap()
            })
        } else {
            (run_one(&budget), budget)
        };
        #[cfg(not(target_os = "linux"))]
        let mut outcome = run_one(&budget);
        if let Err(e) = budget.check() {
            outcome = Outcome::Fail(e);
        }
        remaining = budget.remaining.get();
        if let Err(e) = remove_scratch(&dir) {
            outcome = Outcome::Fail(format!("cleanup: {e}"));
        }
        let (status, detail) = match outcome {
            Outcome::Pass => {
                passed_ids.insert(case.id.as_str());
                passed += 1;
                ("pass", Json::Null)
            }
            Outcome::Fail(reason) => {
                failed += 1;
                // Keep a bounded excerpt even for a megabyte-long diff line.
                let excerpt: String = reason.chars().take(4096).collect();
                ("fail", excerpt.into())
            }
            Outcome::Unsupported(reason) => {
                if missing_on_host && reason == Reason::MissingFacility {
                    missing_facilities += 1;
                }
                skipped += 1;
                ("unsupported", reason.as_str().into())
            }
            Outcome::RefusedName => {
                refused_names += 1;
                ("unsupported", Reason::MissingFacility.as_str().into())
            }
        };
        records.push(Json::object([
            ("id", case.id.clone().into()),
            ("status", status.into()),
            ("detail", detail),
        ]));
    }
    #[cfg(target_os = "linux")]
    host::end_strays(root).op("end what the suite left running")?;
    // A host declaration alone cannot complete a suite. Inferred skips
    // and shared-account restrictions still leave it incomplete.
    let ok = passed + refused_names > 0
        && passed + refused_names + missing_facilities + others == suite.cases.len();
    let options = options::Inventory::load(&suite.program)
        .map(|inventory| {
            inventory.record(
                path,
                &suite.program,
                &suite.cases,
                Some(&passed_ids),
                &answered,
            )
        })
        .transpose()?
        .unwrap_or(Json::Null);
    Ok((
        Json::object([
            ("program", suite.program.into()),
            ("host", env::consts::OS.into()),
            ("arch", env::consts::ARCH.into()),
            ("form", "individual".into()),
            ("options", options),
            ("passed", Json::number(passed)),
            ("failed", Json::number(failed)),
            ("unsupported", Json::number(skipped + refused_names)),
            ("cases", Json::Array(records)),
        ]),
        ok,
    ))
}

fn unwritable_stdout() -> io::Result<Stdio> {
    // FreeBSD pipes are bidirectional. Use a read-only descriptor so
    // write(2) reports EBADF even when the other pipe end is gone.
    #[cfg(target_os = "freebsd")]
    return File::open("/dev/null").map(Stdio::from);
    #[cfg(not(target_os = "freebsd"))]
    Ok(Stdio::from(io::pipe()?.0))
}

fn run() -> Result<bool> {
    if env::args_os().skip(1).eq(["__fixture"]) {
        process_fixture::worker()?;
        return Ok(true);
    }
    let mut args = env::args_os().skip(1).peekable();
    #[cfg(target_os = "freebsd")]
    let machine = args.next_if(|arg| arg == "--root").is_some();
    #[cfg(not(target_os = "freebsd"))]
    let machine = false;
    let rooted = if machine {
        #[cfg(target_os = "freebsd")]
        host::whole_machine()?;
        Rooted::Machine
    } else if host::contained_root()? {
        Rooted::Contained
    } else {
        Rooted::No
    };
    const USAGE: &str =
        "Usage: breplay [--nice VALUE] [--installed] BINARY SUITE NEW_WORK_ROOT [ALIAS ...]
       breplay [--nice VALUE] --all BINARIES SUITES NEW_WORK_ROOT
On FreeBSD, --root before the rest runs only the cases that need root, and changes the machine.";
    let mut first = args.next().ok_or(USAGE)?;
    if first == "--nice" {
        let value = args
            .next()
            .and_then(|s| s.into_string().ok())
            .ok_or(USAGE)?;
        renice_to(&value)?;
        first = args.next().ok_or(USAGE)?;
    }
    if first == "--option-map" {
        if rooted != Rooted::No {
            return Err("option mapping requires an unprivileged account".into());
        }
        let mut next = args.next().ok_or(USAGE)?;
        // A host repository's own rows, for commands it builds and this
        // inventory leaves out, arrive on stdin.
        let extra: &'static str = if next == "--extra-rows" {
            use std::io::Read;
            next = args.next().ok_or(USAGE)?;
            let mut rows = String::new();
            std::io::stdin().read_to_string(&mut rows)?;
            rows.leak()
        } else {
            ""
        };
        let path = PathBuf::from(next);
        let system = args.next();
        if args.next().is_some() {
            return Err("expected a suite directory and an optional host".into());
        }
        let suite = Suite::parse(&fs::read_to_string(path.join("manifest.json"))?)?;
        let inventory =
            options::Inventory::load_with(&suite.program, extra).ok_or("no option inventory")?;
        // Only a host run has host answers. The guest keeps the goldens.
        let answered = if system.is_some_and(|s| s != "breenix") {
            variants::answered(&suite, &variants::load(&path, &suite)?)
        } else {
            Default::default()
        };
        println!(
            "{}",
            inventory.record(&path, &suite.program, &suite.cases, None, &answered)?
        );
        return Ok(true);
    }
    // A program of a folder that scripts/install.sh made runs as it is there.
    let installed = first == "--installed";
    if installed {
        first = args.next().ok_or(USAGE)?;
    }
    let binary = PathBuf::from(first);
    if binary == Path::new("--all") {
        let mut path = || args.next().map(PathBuf::from).ok_or(USAGE);
        let (binaries, suites, root) = (path()?, path()?, path()?);
        if args.next().is_some() {
            return Err(USAGE.into());
        }
        return every::replay(rooted == Rooted::Machine, &binaries, &suites, &root);
    }
    if rooted == Rooted::Contained && binary == Path::new("__pty-job") {
        return Err("PTY supervision requires an unprivileged account".into());
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    if binary == Path::new("__pty-job") {
        job::supervise()?;
        return Ok(true);
    }
    #[cfg(target_os = "linux")]
    if binary == Path::new("__pty-job") {
        terminal::job(args).op("supervise Linux PTY job")?;
        return Ok(true);
    }
    let binary = binary.canonicalize().map_err(|e| format!("{}: {e}", binary.display()))?;
    if !binary.is_file() {
        return Err("expected a prebuilt executable".into());
    }
    let path = PathBuf::from(args.next().ok_or(USAGE)?)
        .canonicalize()
        .op("resolve suite path")?;
    let root = PathBuf::from(args.next().ok_or(USAGE)?);
    let suite = Suite::parse(&fs::read_to_string(path.join("manifest.json")).op("read manifest")?)?;
    let oracle = path.join("golden/ORACLE");
    if oracle.try_exists().op("locate reference versions")? {
        let release = include_str!("../../../userland/COREUTILS-REFERENCE").trim();
        for row in fs::read_to_string(&oracle)
            .map_err(|e| format!("{}: {e}", oracle.display()))?
            .lines()
        {
            let version = row.rsplit('\t').next().unwrap_or_default();
            if version.contains("coreutils")
                && version
                    .strip_prefix("coreutils ")
                    .and_then(|v| v.split('-').next())
                    != Some(release)
            {
                return Err(format!(
                    "expected coreutils {release}, recapture with bcapture --linux: {row}"
                )
                .into());
            }
        }
    }
    if rooted == Rooted::Contained {
        root_suite(&suite)?;
    }
    // The cases give up root, and still have to reach the programs and the case directory.
    DirBuilder::new()
        .mode(if rooted == Rooted::Machine { 0o755 } else { 0o700 })
        .create(&root)
        .op("create work root")?;
    let result = root
        .canonicalize()
        .op("resolve work root")
        .map_err(Into::into)
        .and_then(|dir| {
            replay(
                rooted,
                &path,
                suite,
                installed,
                &binary,
                &dir,
                args,
            )
        });
    remove_scratch(&root).op("remove work root")?;
    let (record, ok) = result?;
    println!("{record}");
    Ok(ok)
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    match host::init() {
        Ok(None) => (),
        Ok(Some(code)) => return code,
        Err(e) => {
            eprintln!("breplay: {e}");
            return ExitCode::from(2);
        }
    }
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("breplay: {e}");
            ExitCode::from(2)
        }
    }
}
