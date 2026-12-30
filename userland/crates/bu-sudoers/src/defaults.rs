//! The Defaults settings: which ones sudoers(5) has, what form each takes, and
//! what this carries out of them.
use super::{
    rules::{Host, Item, What, Who},
    Kind,
};
use bu_regex::Regex;
use bu_sys::shell::Limit;

/// The form of a setting.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// On or off, without a value.
    Flag,
    /// With a value, alone, or off.
    Choice,
    /// With a value or off.
    Value,
    /// With a value.
    Fixed,
    /// Like `Value` and `Fixed`, for an absolute path.
    Path,
    FixedPath,
    /// Words that can be added and taken away.
    List,
}
use Shape::*;

/// What this does with a setting.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Care {
    /// It is carried out. A value that is wrong could lift a restriction.
    Done,
    /// It is carried out, and nobody gets more when it is lost.
    Comfort,
    /// It says what is so in any case, it is a detail of something that is
    /// refused itself, or it has no effect in the original on Linux either.
    Same,
    /// It is not carried out, and sudo says so and goes on.
    Skip,
    /// It is not carried out, and without it someone could do more, or a record
    /// would be missing. When it is on, the policy is refused.
    Stop,
}

/// For the limits that sudo sets only on Linux and Breenix. `elsewhere` is what it does with the
/// setting on the other systems.
const fn done_on_linux_and_breenix_or(elsewhere: Care) -> Care {
    match cfg!(any(target_os = "linux", target_os = "breenix")) {
        true => Care::Done,
        false => elsewhere,
    }
}

/// Every setting of sudoers(5).
const SETTINGS: &[(&str, Shape, Care)] = &[
    ("admin_flag", Value, Care::Comfort),
    ("always_query_group_plugin", Flag, Care::Same),
    ("always_set_home", Flag, Care::Done),
    ("apparmor_profile", Fixed, Care::Stop),
    ("authenticate", Flag, Care::Done),
    ("authfail_message", Fixed, Care::Comfort),
    ("badpass_message", Fixed, Care::Comfort),
    ("case_insensitive_group", Flag, Care::Done),
    ("case_insensitive_user", Flag, Care::Done),
    ("closefrom", Fixed, Care::Done),
    ("closefrom_override", Flag, Care::Done),
    ("cmddenial_message", Fixed, Care::Comfort),
    ("command_timeout", Value, Care::Done),
    ("compress_io", Flag, Care::Comfort),
    ("editor", FixedPath, Care::Done),
    ("env_check", List, Care::Done),
    ("env_delete", List, Care::Done),
    ("env_editor", Flag, Care::Done),
    ("env_file", Path, Care::Comfort),
    ("env_keep", List, Care::Done),
    ("env_reset", Flag, Care::Done),
    ("exec_background", Flag, Care::Skip),
    ("exempt_group", Value, Care::Done),
    ("fast_glob", Flag, Care::Same),
    ("fdexec", Choice, Care::Done),
    ("fqdn", Flag, Care::Done),
    ("group_plugin", Fixed, Care::Stop),
    ("ignore_audit_errors", Flag, Care::Same),
    ("ignore_dot", Flag, Care::Done),
    ("ignore_iolog_errors", Flag, Care::Done),
    ("ignore_local_sudoers", Flag, Care::Same),
    ("ignore_logfile_errors", Flag, Care::Done),
    ("ignore_unknown_defaults", Flag, Care::Comfort),
    ("insults", Flag, Care::Comfort),
    ("intercept", Flag, Care::Stop),
    ("intercept_allow_setid", Flag, Care::Same),
    ("intercept_authenticate", Flag, Care::Same),
    ("intercept_type", Fixed, Care::Same),
    ("intercept_verify", Flag, Care::Same),
    ("iolog_dir", FixedPath, Care::Comfort),
    ("iolog_file", Fixed, Care::Comfort),
    ("iolog_flush", Flag, Care::Comfort),
    ("iolog_group", Value, Care::Comfort),
    ("iolog_mode", Fixed, Care::Comfort),
    ("iolog_user", Value, Care::Comfort),
    ("lecture", Choice, Care::Comfort),
    ("lecture_file", Path, Care::Comfort),
    ("lecture_status_dir", FixedPath, Care::Comfort),
    ("limitprivs", Fixed, Care::Same),
    ("listpw", Choice, Care::Done),
    ("log_allowed", Flag, Care::Done),
    ("log_denied", Flag, Care::Done),
    ("log_exit_status", Flag, Care::Done),
    ("log_format", Fixed, Care::Skip),
    ("log_host", Flag, Care::Comfort),
    ("log_input", Flag, Care::Done),
    ("log_output", Flag, Care::Done),
    ("log_passwords", Flag, Care::Done),
    ("log_server_cabundle", Path, Care::Same),
    ("log_server_keepalive", Flag, Care::Same),
    ("log_server_peer_cert", Path, Care::Same),
    ("log_server_peer_key", Path, Care::Same),
    ("log_server_timeout", Value, Care::Same),
    ("log_server_verify", Flag, Care::Same),
    ("log_servers", List, Care::Stop),
    ("log_stderr", Flag, Care::Done),
    ("log_stdin", Flag, Care::Done),
    ("log_stdout", Flag, Care::Done),
    ("log_subcmds", Flag, Care::Stop),
    ("log_ttyin", Flag, Care::Done),
    ("log_ttyout", Flag, Care::Done),
    ("log_year", Flag, Care::Comfort),
    ("logfile", Path, Care::Done),
    ("loglinelen", Value, Care::Comfort),
    ("long_otp_prompt", Flag, Care::Same),
    ("mail_all_cmnds", Flag, Care::Done),
    ("mail_always", Flag, Care::Done),
    ("mail_badpass", Flag, Care::Done),
    ("mail_no_host", Flag, Care::Done),
    ("mail_no_perms", Flag, Care::Done),
    ("mail_no_user", Flag, Care::Done),
    ("mailerflags", Value, Care::Comfort),
    ("mailerpath", Path, Care::Comfort),
    ("mailfrom", Value, Care::Comfort),
    ("mailsub", Fixed, Care::Comfort),
    ("mailto", Value, Care::Comfort),
    ("match_group_by_gid", Flag, Care::Same),
    ("maxseq", Fixed, Care::Comfort),
    ("netgroup_tuple", Flag, Care::Done),
    ("noexec", Flag, Care::Done),
    ("noninteractive_auth", Flag, Care::Same),
    ("pam_acct_mgmt", Flag, Care::Done),
    ("pam_askpass_service", Fixed, done_on_linux_and_breenix_or(Care::Stop)),
    ("pam_login_service", Fixed, done_on_linux_and_breenix_or(Care::Stop)),
    ("pam_rhost", Flag, Care::Done),
    ("pam_ruser", Flag, Care::Done),
    ("pam_service", Fixed, done_on_linux_and_breenix_or(Care::Stop)),
    ("pam_session", Flag, Care::Done),
    ("pam_setcred", Flag, Care::Done),
    ("pam_silent", Flag, Care::Comfort),
    ("passprompt", Fixed, Care::Comfort),
    ("passprompt_override", Flag, Care::Comfort),
    ("passprompt_regex", List, Care::Done),
    ("passwd_timeout", Value, Care::Done),
    ("passwd_tries", Fixed, Care::Done),
    ("path_info", Flag, Care::Done),
    ("preserve_groups", Flag, Care::Done),
    ("privs", Fixed, Care::Same),
    ("pwfeedback", Flag, Care::Comfort),
    ("requiretty", Flag, Care::Done),
    ("restricted_env_file", Path, Care::Comfort),
    ("rlimit_as", Value, Care::Done),
    ("rlimit_core", Value, Care::Done),
    ("rlimit_cpu", Value, Care::Done),
    ("rlimit_data", Value, Care::Done),
    ("rlimit_fsize", Value, Care::Done),
    ("rlimit_locks", Value, done_on_linux_and_breenix_or(Care::Skip)),
    ("rlimit_memlock", Value, done_on_linux_and_breenix_or(Care::Stop)),
    ("rlimit_nofile", Value, Care::Done),
    ("rlimit_nproc", Value, Care::Done),
    ("rlimit_rss", Value, done_on_linux_and_breenix_or(Care::Skip)),
    ("rlimit_stack", Value, Care::Done),
    ("role", Fixed, Care::Stop),
    ("root_sudo", Flag, Care::Done),
    ("rootpw", Flag, Care::Done),
    ("runas_allow_unknown_id", Flag, Care::Skip),
    ("runas_check_shell", Flag, Care::Done),
    ("runas_default", Fixed, Care::Done),
    ("runaspw", Flag, Care::Done),
    ("runchroot", Value, Care::Done),
    ("runcwd", Value, Care::Done),
    ("secure_path", Value, Care::Done),
    ("selinux", Flag, Care::Same),
    ("set_home", Flag, Care::Done),
    ("set_logname", Flag, Care::Done),
    ("set_utmp", Flag, Care::Skip),
    ("setenv", Flag, Care::Done),
    ("shell_noargs", Flag, Care::Comfort),
    ("stay_setuid", Flag, Care::Stop),
    ("sudoedit_checkdir", Flag, Care::Done),
    ("sudoedit_follow", Flag, Care::Done),
    ("sudoers_locale", Fixed, Care::Skip),
    ("syslog", Choice, Care::Done),
    ("syslog_badpri", Value, Care::Done),
    ("syslog_goodpri", Value, Care::Done),
    ("syslog_maxlen", Fixed, Care::Comfort),
    ("syslog_pid", Flag, Care::Comfort),
    ("targetpw", Flag, Care::Done),
    ("timestamp_timeout", Value, Care::Done),
    ("timestamp_type", Fixed, Care::Done),
    ("timestampdir", FixedPath, Care::Skip),
    ("timestampowner", Fixed, Care::Skip),
    ("tty_tickets", Flag, Care::Done),
    ("type", Fixed, Care::Stop),
    ("umask", Value, Care::Done),
    ("umask_override", Flag, Care::Done),
    ("use_loginclass", Flag, Care::Same),
    ("use_netgroups", Flag, Care::Done),
    ("use_pty", Flag, Care::Done),
    ("user_command_timeouts", Flag, Care::Done),
    ("utmp_runas", Flag, Care::Skip),
    ("verifypw", Choice, Care::Done),
    ("visiblepw", Flag, Care::Done),
];
/// Values that say what is so in any case.
const USUAL: &[(&str, &[u8])] = &[
    ("log_format", b"sudo"),
    ("pam_askpass_service", b"sudo"),
    ("pam_login_service", b"sudo-i"),
    ("pam_service", b"sudo"),
    ("sudoers_locale", b"C.UTF-8"),
    ("timestampowner", b"root"),
];
/// The settings that say what a netgroup matches. They have to be known before any
/// rule is looked at, so no entry for a target or for a command can have one.
pub(super) const NETGROUPS: [&str; 2] = ["netgroup_tuple", "use_netgroups"];

/// The settings whose loss leaves everyone with less, and the state in which
/// that is so.
const LOOSE: &[(&str, bool)] = &[
    ("authenticate", false),
    ("closefrom_override", true),
    ("env_delete", false),
    ("env_editor", true),
    ("env_reset", false),
    ("exempt_group", true),
    ("log_input", false),
    ("log_output", false),
    // One of these left out logs a password that was to have no place there.
    ("log_passwords", true),
    ("log_stderr", false),
    ("log_stdin", false),
    ("log_stdout", false),
    ("log_ttyin", false),
    ("log_ttyout", false),
    ("noexec", false),
    ("pam_acct_mgmt", false),
    ("pam_session", false),
    ("pam_setcred", false),
    ("preserve_groups", true),
    ("requiretty", false),
    ("root_sudo", true),
    ("runas_check_shell", false),
    ("secure_path", false),
    ("setenv", true),
    ("sudoedit_checkdir", false),
    ("sudoedit_follow", true),
    ("tty_tickets", false),
    ("use_pty", false),
    ("user_command_timeouts", true),
    ("visiblepw", true),
];

/// Whether a policy without this setting, on or off, could let someone do more,
/// or leave a call without its record. That is unknown for the names that
/// sudoers(5) does not have, and the original goes on without those.
pub(super) fn restricts(name: &str, on: bool) -> bool {
    let known = SETTINGS.iter().find(|own| own.0 == name);
    known.is_some_and(|own| match own.2 {
        Care::Done => !LOOSE.contains(&(name, on)),
        Care::Stop => on,
        _ => false,
    })
}

/// Why a setting is not taken.
pub(super) struct Fault {
    pub kind: Kind,
    pub why: String,
}

/// `ZZZZZZ` with 36 digits, the highest number that the name of a log has.
const MAXSEQ: u64 = 36u64.pow(6) - 1;

/// The variables that a reset environment keeps without an `env_keep`, beside `CHECK`.
const KEEP: &[&str] = &[
    "COLORS",
    "DISPLAY",
    "DPKG_COLORS",
    "HOSTNAME",
    "KRB5CCNAME",
    "LS_COLORS",
    "PATH",
    "PS1",
    "PS2",
    "XAUTHORITY",
    "XAUTHORIZATION",
    "XDG_CURRENT_DESKTOP",
];

/// Variables that change what a program loads or runs. They come from the
/// caller only where the rule lets the caller name them.
const DELETE: &[&str] = &[
    "LD_*",
    "DYLD_*",
    "LDR_*",
    "_RLD*",
    "LIBPATH",
    "SHLIB_PATH",
    "IFS",
    "CDPATH",
    "ENV",
    "BASH_ENV",
    "BASHOPTS",
    "SHELLOPTS",
    "PS4",
    "GLOBIGNORE",
    "LOCALDOMAIN",
    "RES_OPTIONS",
    "HOSTALIASES",
    "NLSPATH",
    "PATH_LOCALE",
    "TERMCAP",
    "TERMINFO",
    "TERMINFO_DIRS",
    "TERMPATH",
    "PERL*",
    "PYTHON*",
    "RUBY*",
    "JAVA_TOOL_OPTIONS",
    "ZDOTDIR",
    "FPATH",
    "NULLCMD",
    "READNULLCMD",
    "TMPPREFIX",
    "*=()*",
];
/// Variables that programs use in formats and file names. A reset environment keeps
/// them too, if their values are harmless.
const CHECK: &[&str] = &["COLORTERM", "LANG", "LANGUAGE", "LC_*", "LINGUAS", "TERM", "TZ"];

/// One parameter of a Defaults entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub name: String,
    /// False after an odd number of `!`.
    pub on: bool,
    pub value: Option<(Operator, Vec<u8>)>,
}

/// Whom or what a Defaults entry is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    All,
    Host(Vec<Item<Host>>),
    User(Vec<Item<Who>>),
    Runas(Vec<Item<Who>>),
    Command(Vec<Item<What>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub scope: Scope,
    pub settings: Vec<Setting>,
}

/// When -l or -v asks for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// Unless none of the caller's commands needs one.
    All,
    /// Unless one of them needs none.
    Any,
    Always,
    Never,
}

/// Which later calls of sudo a password is remembered for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remember {
    /// Those in the same terminal session, or without a terminal, of the same
    /// parent process.
    Terminal,
    /// Those of the same parent process.
    Parent,
    /// All of the user.
    Global,
}

/// When the lecture comes before the question for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lecture {
    Never,
    /// Until the caller has given the right password after it.
    Once,
    Always,
}

/// Which commands run from an open file, so that nobody can put another file in
/// the place of the one that was checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Descriptor {
    /// Those with a digest.
    Digest,
    Always,
    Never,
}

/// The facilities of syslog(3) that sudoers(5) lists, and their numbers.
const FACILITIES: &[(&str, u8)] = &[
    ("user", 1),
    ("daemon", 3),
    ("auth", 4),
    ("authpriv", 10),
    ("local0", 16),
    ("local1", 17),
    ("local2", 18),
    ("local3", 19),
    ("local4", 20),
    ("local5", 21),
    ("local6", 22),
    ("local7", 23),
];
/// The priorities, whose numbers are their places.
const PRIORITIES: [&str; 8] = [
    "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Defaults {
    pub env_reset: bool,
    pub env_keep: Vec<Vec<u8>>,
    /// What goes when its value has a `%` or a `/`, and stays otherwise.
    pub env_check: Vec<Vec<u8>>,
    /// What goes from an environment that is not reset.
    pub env_delete: Vec<Vec<u8>>,
    pub env_editor: bool,
    /// Whether a rule without a PASSWD or NOPASSWD tag needs a password.
    pub authenticate: bool,
    pub requiretty: bool,
    pub root_sudo: bool,
    pub preserve_groups: bool,
    /// Set HOME as -H does: each time, or for -s only.
    pub always_set_home: bool,
    pub set_home: bool,
    /// Bits to add to the caller's umask, or with the override its value.
    pub umask: Option<u32>,
    /// Whether a setting gave `umask`, `!umask` too, so that the session's does
    /// not replace it.
    pub umask_set: bool,
    pub umask_override: bool,
    pub listpw: Listing,
    pub verifypw: Listing,
    pub passprompt: Option<Vec<u8>>,
    /// Whether it also stands in for a question of a module that is not the usual one.
    pub passprompt_override: bool,
    /// What the modules of /etc/pam.d are asked for: whether the account may be used, the
    /// credentials, and a session.
    pub pam_acct_mgmt: bool,
    pub pam_setcred: bool,
    pub pam_session: bool,
    /// Whether they say less, and hear the caller's name and this host's.
    pub pam_silent: bool,
    pub pam_ruser: bool,
    pub pam_rhost: bool,
    /// The services with their rules: for a command, for -i, and for -A.
    pub pam_service: Vec<u8>,
    pub pam_login_service: Vec<u8>,
    pub pam_askpass_service: Option<Vec<u8>>,
    pub badpass_message: Vec<u8>,
    pub setenv: bool,
    /// Run commands on a pseudoterminal of their own.
    pub use_pty: bool,
    /// Keep a command from running other commands, without a tag that says so.
    pub noexec: bool,
    /// Whether sudoedit refuses files in directories that the caller can write.
    pub sudoedit_checkdir: bool,
    /// Whether sudoedit opens files through symbolic links.
    pub sudoedit_follow: bool,
    pub secure_path: Option<Vec<u8>>,
    /// The absolute paths of the editors for visudo and sudoedit. The first
    /// that exists is for callers who name none.
    pub editor: Vec<u8>,
    /// Minutes. At 0 sudo asks each time, and a negative number has no end.
    pub timestamp_timeout: f64,
    pub timestamp_type: Remember,
    pub passwd_tries: u32,
    /// Minutes that one question waits. 0 has no end.
    pub passwd_timeout: f64,
    /// Whose password sudo asks for: root's, that of `runas_default`, or the
    /// target's. The first that is on counts.
    pub rootpw: bool,
    pub runaspw: bool,
    pub targetpw: bool,
    /// The target without -u.
    pub runas_default: Vec<u8>,
    /// A group whose members sudo asks for no password.
    pub exempt_group: Option<Vec<u8>>,
    pub logfile: Option<Vec<u8>>,
    pub log_host: bool,
    pub log_year: bool,
    /// The width of the log file's lines. 0 has no end.
    pub loglinelen: usize,
    /// Whether the records also say how a command ended.
    pub log_exit_status: bool,
    /// The streams of a command that go into a log of the session: its standard
    /// input, output, and error, where they are no terminal, and what it reads
    /// from the terminal and writes there.
    pub logs: [bool; 5],
    /// Where the logs go: a directory, and the name below it.
    pub iolog_dir: Vec<u8>,
    pub iolog_file: Vec<u8>,
    /// Who gets them, where that is not root.
    pub iolog_user: Option<Vec<u8>>,
    pub iolog_group: Option<Vec<u8>>,
    pub iolog_mode: u32,
    /// Whether each event is written at once.
    pub iolog_flush: bool,
    pub compress_io: bool,
    /// The highest number of a log.
    pub maxseq: u64,
    /// Whether commands also run when their log cannot be written.
    pub ignore_iolog_errors: bool,
    /// Whether passwords that a command asks for get into the log. Otherwise
    /// these expressions tell what asks for one.
    pub log_passwords: bool,
    pub passprompt_regex: Vec<Vec<u8>>,
    /// The facility for messages to syslogd, if it gets any.
    pub syslog: Option<u8>,
    /// The priorities of what is allowed and of what is refused. Without one,
    /// there is no message.
    pub syslog_goodpri: Option<u8>,
    pub syslog_badpri: Option<u8>,
    /// The length at which a message is split. 0 has no end.
    pub syslog_maxlen: usize,
    pub syslog_pid: bool,
    /// The lowest descriptor that a command does not get.
    pub closefrom: u32,
    /// Whether callers may choose that with -C.
    pub closefrom_override: bool,
    pub lecture: Lecture,
    /// The text, in place of the usual one.
    pub lecture_file: Option<Vec<u8>>,
    /// Where it is noted who has had the lecture.
    pub lecture_status_dir: Vec<u8>,
    /// What is mailed: every call, every command, or calls by those without a
    /// rule at all, without one for this host, and without one for this
    /// command, and calls without the right password.
    pub mail_always: bool,
    pub mail_all_cmnds: bool,
    pub mail_no_user: bool,
    pub mail_no_host: bool,
    pub mail_no_perms: bool,
    pub mail_badpass: bool,
    /// The program that takes the mail, and its arguments.
    pub mailerpath: Option<Vec<u8>>,
    pub mailerflags: Vec<u8>,
    pub mailto: Option<Vec<u8>>,
    /// The caller, unless this names another sender.
    pub mailfrom: Option<Vec<u8>>,
    pub mailsub: Vec<u8>,
    /// Whether a wrong password gets a random insult for an answer.
    pub insults: bool,
    /// Show a star for each byte of a password.
    pub pwfeedback: bool,
    /// Ask for a password where the echo cannot be turned off.
    pub visiblepw: bool,
    /// The last message after too many wrong passwords. `%d` is their number.
    pub authfail_message: Option<Vec<u8>>,
    /// What follows the refusal of a command.
    pub cmddenial_message: Option<Vec<u8>>,
    /// Files with variables for commands. Those of the restricted one have to
    /// pass where the caller's do.
    pub env_file: Option<Vec<u8>>,
    pub restricted_env_file: Option<Vec<u8>>,
    /// The seconds that a command may take. 0 has no end.
    pub command_timeout: u32,
    /// Whether callers may choose a lower limit with -T.
    pub user_command_timeouts: bool,
    /// The empty file that the first use leaves for an administrator.
    pub admin_flag: Option<Vec<u8>>,
    /// Where commands run: a path, one that starts with `~`, or `*` for where
    /// the caller is or says with -D.
    pub runcwd: Option<Vec<u8>>,
    /// The root directory of commands in the same forms, with -R.
    pub runchroot: Option<Vec<u8>>,
    /// Whether it is in doubt which `runchroot` holds.
    pub unrooted: bool,
    pub use_netgroups: bool,
    /// Whether a triple of a netgroup has to have both the host and the user.
    pub netgroup_tuple: bool,
    /// Whether it is in doubt what these two are.
    pub(crate) netgroups_open: bool,
    pub fdexec: Descriptor,
    /// Whether LOGNAME and USER name the target.
    pub set_logname: bool,
    /// Whether sudo without a command starts a shell.
    pub shell_noargs: bool,
    /// Whether a caller may learn that a command does not exist.
    pub path_info: bool,
    /// Whether the current directory in PATH does not count.
    pub ignore_dot: bool,
    /// Whether the target needs a shell of /etc/shells.
    pub runas_check_shell: bool,
    /// Whether calls that are allowed, and those that are refused, get into the
    /// log file and to syslogd.
    pub log_allowed: bool,
    pub log_denied: bool,
    /// Whether commands also run when the log file cannot be written.
    pub ignore_logfile_errors: bool,
    /// The resource limits that the policy sets for commands.
    pub limits: Vec<(Limit, Ceiling)>,
    /// Whether /etc/hosts says what this host's full name is.
    pub fqdn: bool,
    pub case_insensitive_user: bool,
    pub case_insensitive_group: bool,
    pub ignore_unknown_defaults: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ceiling {
    /// The caller's limit, whatever limits.conf(5) says.
    Caller,
    /// A soft and a hard limit. An absent one is no limit.
    Own([Option<u64>; 2]),
}

fn names(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|name| name.as_bytes().to_vec()).collect()
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            env_reset: true,
            env_keep: names(KEEP),
            env_check: names(CHECK),
            env_delete: names(DELETE),
            env_editor: true,
            authenticate: true,
            requiretty: false,
            root_sudo: true,
            preserve_groups: false,
            always_set_home: false,
            set_home: false,
            umask: Some(0o022),
            umask_set: false,
            umask_override: false,
            listpw: Listing::Any,
            verifypw: Listing::All,
            passprompt: None,
            passprompt_override: false,
            pam_acct_mgmt: true,
            pam_setcred: true,
            pam_session: true,
            pam_silent: true,
            pam_ruser: true,
            pam_rhost: false,
            pam_service: b"sudo".to_vec(),
            pam_login_service: b"sudo-i".to_vec(),
            pam_askpass_service: None,
            badpass_message: b"Sorry, try again.".to_vec(),
            setenv: false,
            // A terminal of Breenix has no request that pushes input (TIOCSTI).
            use_pty: !cfg!(target_os = "breenix"),
            noexec: false,
            sudoedit_checkdir: true,
            sudoedit_follow: false,
            secure_path: None,
            editor: b"/usr/bin/editor:/bin/vi".to_vec(),
            timestamp_timeout: 5.0,
            timestamp_type: Remember::Terminal,
            passwd_tries: 3,
            passwd_timeout: 5.0,
            rootpw: false,
            runaspw: false,
            targetpw: false,
            runas_default: b"root".to_vec(),
            exempt_group: None,
            logfile: None,
            log_host: false,
            log_year: false,
            loglinelen: 80,
            log_exit_status: false,
            logs: [false; 5],
            iolog_dir: b"/var/log/sudo-io".to_vec(),
            iolog_file: b"%{seq}".to_vec(),
            iolog_user: None,
            iolog_group: None,
            iolog_mode: 0o600,
            iolog_flush: false,
            compress_io: true,
            maxseq: MAXSEQ,
            ignore_iolog_errors: false,
            log_passwords: true,
            passprompt_regex: names(&["[Pp]assword[: ]*"]),
            // authpriv, notice, and alert.
            syslog: Some(10),
            syslog_goodpri: Some(5),
            syslog_badpri: Some(1),
            syslog_maxlen: 960,
            syslog_pid: false,
            closefrom: 3,
            closefrom_override: false,
            lecture: Lecture::Never,
            lecture_file: None,
            lecture_status_dir: b"/var/lib/sudo/lectured".to_vec(),
            mail_always: false,
            mail_all_cmnds: false,
            mail_no_user: true,
            mail_no_host: false,
            mail_no_perms: false,
            mail_badpass: false,
            mailerpath: Some(b"/usr/sbin/sendmail".to_vec()),
            mailerflags: b"-t".to_vec(),
            mailto: Some(b"root".to_vec()),
            mailfrom: None,
            mailsub: b"*** SECURITY information for %h ***".to_vec(),
            insults: false,
            pwfeedback: false,
            visiblepw: false,
            authfail_message: None,
            cmddenial_message: None,
            env_file: None,
            restricted_env_file: None,
            command_timeout: 0,
            user_command_timeouts: false,
            admin_flag: Some(b"~/.sudo_as_admin_successful".to_vec()),
            runcwd: None,
            runchroot: None,
            unrooted: false,
            use_netgroups: true,
            netgroup_tuple: false,
            netgroups_open: false,
            fdexec: Descriptor::Digest,
            set_logname: true,
            shell_noargs: false,
            path_info: true,
            ignore_dot: false,
            runas_check_shell: false,
            log_allowed: true,
            log_denied: true,
            ignore_logfile_errors: true,
            limits: vec![(Limit::Core, Ceiling::Own([Some(0); 2]))],
            fqdn: true,
            case_insensitive_user: true,
            case_insensitive_group: true,
            ignore_unknown_defaults: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Set,
    Add,
    Remove,
}

impl Setting {
    /// The parameter as a listing shows it.
    pub fn shown(&self) -> Vec<u8> {
        let mut shown = if self.on { Vec::new() } else { b"!".to_vec() };
        shown.extend(self.name.bytes());
        if let Some((operator, value)) = &self.value {
            shown.extend(match operator {
                Operator::Set => &b"="[..],
                Operator::Add => b"+=",
                Operator::Remove => b"-=",
            });
            shown.extend(written(value));
        }
        shown
    }
}
/// A name or a value as the policy can have it: in quotes if it has blanks, and
/// otherwise with a backslash in front of what would end it.
pub fn written(text: &[u8]) -> Vec<u8> {
    let quoted = text.iter().any(u8::is_ascii_whitespace);
    let special: &[u8] = if quoted { b"\"" } else { b",:=#\"" };
    let text = escaped(text, special);
    if quoted {
        return [b"\"", &text[..], b"\""].concat();
    }
    text
}
/// The text with a backslash in front of each of these characters.
pub fn escaped(text: &[u8], special: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in text {
        if special.contains(&byte) {
            out.push(b'\\');
        }
        out.push(byte);
    }
    out
}

impl Defaults {
    /// Apply an entry that the parser has checked, if it holds. Where that is in
    /// doubt, only what it takes from the caller counts.
    pub(super) fn take(&mut self, entry: &Entry, holds: Option<bool>) {
        for setting in &entry.settings {
            let name = &setting.name[..];
            let takes = setting.value.is_none() && LOOSE.contains(&(name, !setting.on));
            let time = name == "command_timeout";
            if name == "runchroot" && holds != Some(false) {
                self.unrooted = holds.is_none();
            }
            if NETGROUPS.contains(&name) && holds != Some(false) {
                self.netgroups_open = holds.is_none();
            }
            if holds == Some(true) || holds.is_none() && (takes || time) {
                let before = self.command_timeout;
                let _ = self.apply(setting);
                if holds.is_none() && before > 0 {
                    let least = [before, self.command_timeout].into_iter();
                    self.command_timeout = least.filter(|time| *time > 0).min().unwrap_or(0);
                }
            }
        }
    }

    /// Take one setting, or say why it is not taken. Nothing has changed then.
    pub(super) fn apply(&mut self, setting: &Setting) -> Result<(), Fault> {
        let (name, on) = (&setting.name[..], setting.on);
        let Some(&(_, shape, care)) = SETTINGS.iter().find(|own| own.0 == name) else {
            return Err(Fault {
                kind: Kind::Unknown,
                why: format!("unknown defaults entry \"{name}\""),
            });
        };
        let bad = |why| Fault {
            kind: if restricts(name, on) {
                Kind::Stop
            } else {
                Kind::Broken
            },
            why,
        };
        let missing = || bad(format!("no value specified for \"{name}\""));
        let value = match &setting.value {
            Some((Operator::Add, _)) if shape != List => {
                return Err(bad(format!("invalid operator \"+=\" for \"{name}\"")));
            }
            Some((Operator::Remove, _)) if shape != List => {
                return Err(bad(format!("invalid operator \"-=\" for \"{name}\"")));
            }
            Some(_) if shape == Flag => {
                return Err(bad(format!("option \"{name}\" does not take a value")));
            }
            Some((_, value)) => Some(value),
            None if on && !matches!(shape, Flag | Choice) => return Err(missing()),
            None if !on && matches!(shape, Fixed | FixedPath) => return Err(missing()),
            None => None,
        };
        if let Some(value) = value {
            if matches!(shape, Path | FixedPath) && !value.starts_with(b"/") {
                return Err(bad(format!("values for \"{name}\" must start with a '/'")));
            }
            if ["admin_flag", "runchroot", "runcwd"].contains(&name)
                && !value.starts_with(b"/")
                && !value.starts_with(b"~")
                && value != b"*"
            {
                let why = format!("values for \"{name}\" must start with a '/', '~', or '*'");
                return Err(bad(why));
            }
        }
        match care {
            Care::Same => return Ok(()),
            Care::Skip | Care::Stop => {
                let usual = value.is_some_and(|value| USUAL.contains(&(name, &value[..])));
                if !on || usual {
                    return Ok(());
                }
                return Err(Fault {
                    kind: if care == Care::Stop {
                        Kind::Stop
                    } else {
                        Kind::Lacking
                    },
                    why: format!("the setting \"{name}\" is not supported"),
                });
            }
            Care::Done | Care::Comfort => {}
        }
        match shape {
            Flag => {
                self.switch(name, on);
                Ok(())
            }
            List => {
                if let Some(value) = value.filter(|_| name == "passprompt_regex") {
                    for word in words(value) {
                        let shown = String::from_utf8_lossy(word);
                        let failed = |e| bad(format!("invalid regular expression \"{shown}\": {e}"));
                        prompt(word).map_err(failed)?;
                    }
                }
                self.words(name, setting.value.as_ref());
                Ok(())
            }
            _ => {
                let done = self.scalar(name, on, value.map(Vec::as_slice));
                done.ok_or_else(|| {
                    let value = String::from_utf8_lossy(value.map_or(b"", Vec::as_slice));
                    bad(format!(
                        "value \"{value}\" is invalid for option \"{name}\""
                    ))
                })
            }
        }
    }

    fn switch(&mut self, name: &str, on: bool) {
        let [stdin, stdout, stderr, ttyin, ttyout] = &mut self.logs;
        *match name {
            "log_input" => {
                (*stdin, *ttyin) = (on, on);
                return;
            }
            "log_output" => {
                (*stdout, *stderr, *ttyout) = (on, on, on);
                return;
            }
            "log_stderr" => stderr,
            "log_stdin" => stdin,
            "log_stdout" => stdout,
            "log_ttyin" => ttyin,
            "log_ttyout" => ttyout,
            "tty_tickets" => {
                // The older name for two of the types.
                self.timestamp_type = if on {
                    Remember::Terminal
                } else {
                    Remember::Global
                };
                return;
            }
            "always_set_home" => &mut self.always_set_home,
            "authenticate" => &mut self.authenticate,
            "case_insensitive_group" => &mut self.case_insensitive_group,
            "case_insensitive_user" => &mut self.case_insensitive_user,
            "closefrom_override" => &mut self.closefrom_override,
            "compress_io" => &mut self.compress_io,
            "env_editor" => &mut self.env_editor,
            "env_reset" => &mut self.env_reset,
            "fqdn" => &mut self.fqdn,
            "ignore_dot" => &mut self.ignore_dot,
            "ignore_iolog_errors" => &mut self.ignore_iolog_errors,
            "ignore_logfile_errors" => &mut self.ignore_logfile_errors,
            "ignore_unknown_defaults" => &mut self.ignore_unknown_defaults,
            "insults" => &mut self.insults,
            "iolog_flush" => &mut self.iolog_flush,
            "log_allowed" => &mut self.log_allowed,
            "log_denied" => &mut self.log_denied,
            "log_exit_status" => &mut self.log_exit_status,
            "log_host" => &mut self.log_host,
            "log_passwords" => &mut self.log_passwords,
            "log_year" => &mut self.log_year,
            "mail_all_cmnds" => &mut self.mail_all_cmnds,
            "mail_always" => &mut self.mail_always,
            "mail_badpass" => &mut self.mail_badpass,
            "mail_no_host" => &mut self.mail_no_host,
            "mail_no_perms" => &mut self.mail_no_perms,
            "mail_no_user" => &mut self.mail_no_user,
            "noexec" => &mut self.noexec,
            "pam_acct_mgmt" => &mut self.pam_acct_mgmt,
            "pam_rhost" => &mut self.pam_rhost,
            "pam_ruser" => &mut self.pam_ruser,
            "pam_session" => &mut self.pam_session,
            "pam_setcred" => &mut self.pam_setcred,
            "pam_silent" => &mut self.pam_silent,
            "passprompt_override" => &mut self.passprompt_override,
            "path_info" => &mut self.path_info,
            "preserve_groups" => &mut self.preserve_groups,
            "pwfeedback" => &mut self.pwfeedback,
            "requiretty" => &mut self.requiretty,
            "root_sudo" => &mut self.root_sudo,
            "rootpw" => &mut self.rootpw,
            "runas_check_shell" => &mut self.runas_check_shell,
            "runaspw" => &mut self.runaspw,
            "set_home" => &mut self.set_home,
            "set_logname" => &mut self.set_logname,
            "setenv" => &mut self.setenv,
            "shell_noargs" => &mut self.shell_noargs,
            "sudoedit_checkdir" => &mut self.sudoedit_checkdir,
            "sudoedit_follow" => &mut self.sudoedit_follow,
            "syslog_pid" => &mut self.syslog_pid,
            "targetpw" => &mut self.targetpw,
            "umask_override" => &mut self.umask_override,
            "netgroup_tuple" => &mut self.netgroup_tuple,
            "use_netgroups" => &mut self.use_netgroups,
            "use_pty" => &mut self.use_pty,
            "user_command_timeouts" => &mut self.user_command_timeouts,
            "visiblepw" => &mut self.visiblepw,
            _ => unreachable!("a flag without a field: {name}"),
        } = on;
    }

    fn words(&mut self, name: &str, value: Option<&(Operator, Vec<u8>)>) {
        let list = match name {
            "env_keep" => &mut self.env_keep,
            "env_check" => &mut self.env_check,
            "passprompt_regex" => &mut self.passprompt_regex,
            _ => &mut self.env_delete,
        };
        let Some((operator, value)) = value else {
            return list.clear();
        };
        let names = words(value).map(<[u8]>::to_vec);
        match operator {
            Operator::Set => *list = names.collect(),
            Operator::Add => list.extend(names),
            Operator::Remove => {
                let gone: Vec<_> = names.collect();
                list.retain(|name| !gone.contains(name));
            }
        }
    }

    /// The answer is nothing for a value that is not right.
    fn scalar(&mut self, name: &str, on: bool, value: Option<&[u8]>) -> Option<()> {
        let text = std::str::from_utf8(value.unwrap_or_default()).ok();
        let own = || value.map(<[u8]>::to_vec);
        let whole = || {
            let digits = |text: &&str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
            text.filter(digits)?.parse::<usize>().ok()
        };
        let minutes = || {
            let number = text?.strip_prefix('-').or(text)?;
            let decimal = number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            text?.parse::<f64>().ok().filter(|_| decimal)
        };
        let listing = |alone| {
            Some(match text? {
                "" if on => alone,
                "" => Listing::Never,
                "all" => Listing::All,
                "any" => Listing::Any,
                "always" => Listing::Always,
                "never" => Listing::Never,
                _ => return None,
            })
        };
        let absolute = |value: &&[u8]| value.split(|&b| b == b':').all(|d| d.starts_with(b"/"));
        let header = |value: &&[u8]| !value.iter().any(u8::is_ascii_control);
        let none = !on;
        match name {
            "authfail_message" => self.authfail_message = own(),
            "badpass_message" => self.badpass_message = own()?,
            "pam_askpass_service" => self.pam_askpass_service = Some(own()?),
            "pam_login_service" => self.pam_login_service = own()?,
            "pam_service" => self.pam_service = own()?,
            "closefrom" => self.closefrom = descriptor(text?)?,
            "cmddenial_message" => self.cmddenial_message = own(),
            "command_timeout" => {
                self.command_timeout = if none { 0 } else { seconds(text?)? };
            }
            "editor" => self.editor = value.filter(absolute)?.to_vec(),
            "env_file" => self.env_file = own(),
            "exempt_group" => self.exempt_group = own(),
            "fdexec" => {
                self.fdexec = match text? {
                    "" if on => Descriptor::Digest,
                    "" | "never" => Descriptor::Never,
                    "always" => Descriptor::Always,
                    "digest_only" => Descriptor::Digest,
                    _ => return None,
                }
            }
            "iolog_dir" => self.iolog_dir = own()?,
            "iolog_file" => self.iolog_file = own().filter(|name| !name.is_empty())?,
            "iolog_group" => self.iolog_group = own(),
            "iolog_mode" => self.iolog_mode = octal(text?, 0o7777)?,
            "iolog_user" => self.iolog_user = own(),
            "lecture" => {
                self.lecture = match text? {
                    "" | "never" if none => Lecture::Never,
                    "never" => Lecture::Never,
                    "" | "once" => Lecture::Once,
                    "always" => Lecture::Always,
                    _ => return None,
                }
            }
            "lecture_file" => self.lecture_file = own(),
            "lecture_status_dir" => self.lecture_status_dir = own()?,
            "listpw" => self.listpw = listing(Listing::Any)?,
            "logfile" => self.logfile = own(),
            "loglinelen" => self.loglinelen = if none { 0 } else { whole()? },
            "mailerflags" => self.mailerflags = own().unwrap_or_default(),
            "mailerpath" => self.mailerpath = own(),
            // Nothing in a header may start another one.
            "mailfrom" | "mailsub" | "mailto" if !value.iter().all(header) => return None,
            "mailfrom" => self.mailfrom = own(),
            "mailsub" => self.mailsub = own()?,
            "mailto" => self.mailto = own(),
            "maxseq" => {
                let number = whole().filter(|n| *n > 0)?;
                self.maxseq = MAXSEQ.min(number as u64);
            }
            "passprompt" => self.passprompt = own(),
            "passwd_timeout" => {
                // A day is as good as no end, and more could not be added to a time.
                let range = |n: &f64| (0.0..=1440.0).contains(n);
                self.passwd_timeout = if none { 0.0 } else { minutes().filter(range)? };
            }
            "passwd_tries" => {
                let tries = whole().filter(|n| (1..=100).contains(n))?;
                self.passwd_tries = tries as u32;
            }
            "restricted_env_file" => self.restricted_env_file = own(),
            "runas_default" => self.runas_default = own()?,
            "runchroot" => self.runchroot = own(),
            "admin_flag" => self.admin_flag = own(),
            "runcwd" => self.runcwd = own(),
            "secure_path" if on => self.secure_path = Some(value.filter(absolute)?.to_vec()),
            "secure_path" => self.secure_path = None,
            "syslog" => {
                self.syslog = match text? {
                    "" if none => None,
                    "" => Some(10),
                    text => Some(FACILITIES.iter().find(|(own, _)| *own == text)?.1),
                }
            }
            "syslog_goodpri" | "syslog_badpri" => {
                let place = match text? {
                    "" | "none" => None,
                    text => Some(PRIORITIES.iter().position(|own| *own == text)? as u8),
                };
                if name == "syslog_goodpri" {
                    self.syslog_goodpri = place
                } else {
                    self.syslog_badpri = place
                }
            }
            "syslog_maxlen" => self.syslog_maxlen = whole()?,
            "timestamp_timeout" => {
                self.timestamp_timeout = if none { 0.0 } else { minutes()? };
            }
            "timestamp_type" => {
                self.timestamp_type = match text? {
                    "tty" => Remember::Terminal,
                    "ppid" => Remember::Parent,
                    "global" => Remember::Global,
                    _ => return None,
                }
            }
            "umask" if none => (self.umask, self.umask_set) = (None, true),
            "umask" => {
                // As in the original, 0777 says the same as !umask.
                self.umask = Some(octal(text?, 0o777)?).filter(|mask| *mask != 0o777);
                self.umask_set = true;
            }
            "verifypw" => self.verifypw = listing(Listing::All)?,
            _ => {
                let which = match name.strip_prefix("rlimit_")? {
                    "as" => Limit::AddressSpace,
                    "core" => Limit::Core,
                    "cpu" => Limit::Cpu,
                    "data" => Limit::Data,
                    "fsize" => Limit::FileSize,
                    "nofile" => Limit::Files,
                    "nproc" => Limit::Processes,
                    #[cfg(any(target_os = "linux", target_os = "breenix"))]
                    "locks" => Limit::Locks,
                    #[cfg(any(target_os = "linux", target_os = "breenix"))]
                    "memlock" => Limit::LockedMemory,
                    #[cfg(any(target_os = "linux", target_os = "breenix"))]
                    "rss" => Limit::Resident,
                    _ => Limit::Stack,
                };
                let own = match text? {
                    _ if none => None,
                    "default" => None,
                    "user" => Some(Ceiling::Caller),
                    text => Some(Ceiling::Own(ceilings(text)?)),
                };
                self.limits.retain(|old| old.0 != which);
                self.limits.extend(own.map(|own| (which, own)));
            }
        }
        Some(())
    }

    /// Whether `env_keep` or `env_check` selects this variable. A pattern with `=` also
    /// covers the value. As with `env_keep`, only such a pattern selects a function of a
    /// shell: the original's `env_check` lets one through by its name.
    pub fn keeps(&self, name: &[u8], value: &[u8]) -> bool {
        let selected = |list: &[Vec<u8>]| listed(list.iter().map(Vec::as_slice), name, value);
        selected(&self.env_keep) || selected(&self.env_check)
    }
}

fn words(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    let words = value.split(|b| b.is_ascii_whitespace());
    words.filter(|word| !word.is_empty())
}
fn octal(text: &str, most: u32) -> Option<u32> {
    let number = u32::from_str_radix(text, 8).ok();
    number.filter(|number| *number <= most && !text.starts_with('+'))
}

/// An expression of `passprompt_regex`. `(?i)` in front of it leaves the case of
/// letters out of it.
pub fn prompt(text: &[u8]) -> Result<Regex, String> {
    let folded = text.strip_prefix(b"(?i)");
    let options = bu_regex::Options {
        icase: folded.is_some(),
        ..bu_regex::Options::default()
    };
    if text.len() > 1024 {
        return Err("too long".into());
    }
    Regex::new_bytes(folded.unwrap_or(text), options).map_err(|e| e.to_string())
}

/// A number for `closefrom` or -C. A command always gets the standard streams.
pub fn descriptor(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let number = text.parse().ok().filter(|_| digits);
    number.filter(|number| (3..=i32::MAX as u32).contains(number))
}

/// A resource limit: one number for both, or a soft and a hard one, where
/// `infinity` is no limit.
fn ceilings(text: &str) -> Option<[Option<u64>; 2]> {
    let one = |text: &str| match text {
        "infinity" => Some(None),
        _ if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) => None,
        _ => text.parse().ok().map(Some),
    };
    let (soft, hard) = text.split_once(',').unwrap_or((text, text));
    let (soft, hard) = (one(soft)?, one(hard)?);
    // The system takes no soft limit above the hard one.
    let fits = hard.is_none_or(|hard| soft.is_some_and(|soft| soft <= hard));
    fits.then_some([soft, hard])
}

/// The seconds of a time limit: numbers with the units d, h, m, and s, the
/// larger ones first, or a number of seconds alone.
pub fn seconds(text: &str) -> Option<u32> {
    let mut rest = text.trim_start();
    let mut total = 0u32;
    let mut last = 0;
    if rest.is_empty() {
        return None;
    }
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let number: u32 = rest[..digits].parse().ok()?;
        let unit = rest.as_bytes().get(digits).map(u8::to_ascii_lowercase);
        let (place, size) = match unit {
            Some(b'd') => (0, 86400),
            Some(b'h') => (1, 3600),
            Some(b'm') => (2, 60),
            Some(b's') => (3, 1),
            None => (3, 1),
            _ => return None,
        };
        if place < last {
            return None;
        }
        last = place;
        total = total.checked_add(number.checked_mul(size)?)?;
        rest = rest.get(digits + 1..).unwrap_or_default();
    }
    (total <= i32::MAX as u32).then_some(total)
}

/// Whether one of the patterns, whose only wildcard is `*`, matches the
/// variable's name, or `NAME=VALUE` for a pattern that has an `=`.
pub fn listed<'a>(patterns: impl IntoIterator<Item = &'a [u8]>, name: &[u8], value: &[u8]) -> bool {
    let whole = [name, b"=", value].concat();
    patterns.into_iter().any(|pattern| {
        if pattern.contains(&b'=') {
            stars(pattern, &whole)
        } else {
            // A function that a shell would import needs its value named too.
            !value.starts_with(b"()") && stars(pattern, name)
        }
    })
}

fn stars(pattern: &[u8], text: &[u8]) -> bool {
    let mut parts = pattern.split(|&b| b == b'*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        if part.is_empty() {
            continue;
        }
        let Some(at) = rest.windows(part.len()).position(|w| w == part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    true
}
