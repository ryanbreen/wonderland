//! The command line.
use bu_opt::{Arg, Spec};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
};

pub const HELP: &str = "\
Usage: sudo [OPTION]... [VAR=VALUE]... COMMAND [ARGUMENT]...
  or:  sudo [OPTION]... [VAR=VALUE]... -i|-s [COMMAND [ARGUMENT]...]
  or:  sudo -l [-U USER] [-u USER] [-g GROUP] [COMMAND [ARGUMENT]...]
  or:  sudo -e [OPTION]... FILE...
  or:  sudo -v | -k | -K | -V | -h
Run COMMAND as another user, root by default, if /etc/sudoers allows it. With
-e, edit copies of each FILE as yourself, and write back what changed.

  -u, --user=USER              run as USER, a name or #UID
  -g, --group=GROUP            run with the primary group GROUP, a name or #GID
  -i, --login                  run the target's shell as a login shell, or
                                 COMMAND through it
  -s, --shell                  run the shell $SHELL names, or COMMAND through it
  -E, --preserve-env           keep the caller's environment, if allowed
      --preserve-env=LIST      keep the variables in LIST, separated by commas
  -H, --set-home               set HOME to the target's home directory
  -P, --preserve-groups        keep the caller's supplementary groups
  -b, --background             run COMMAND in the background
  -C, --close-from=NUM         close the descriptors from NUM up, if allowed, and
                                 not those from the policy's limit up
  -D, --chdir=DIRECTORY        run COMMAND in DIRECTORY, if allowed
  -R, --chroot=DIRECTORY       run COMMAND with the root directory DIRECTORY, if
                                 allowed
  -T, --command-timeout=TIME   end COMMAND after TIME, if allowed: a number of
                                 seconds, or numbers with the units d, h, m,
                                 and s, as in 1h30m
  -e, --edit                   edit each FILE instead of running a command
  -l, --list                   list the caller's rules, or check COMMAND
                                 against them; -ll shows more
  -U, --other-user=USER        with -l, list the rules of USER
  -v, --validate               authenticate, and renew the remembered answer
  -k, --reset-timestamp        forget this session's authentication, or ignore
                                 it for COMMAND
  -K, --remove-timestamp       forget all of the caller's authentications
  -N, --no-update              do not remember this authentication
  -n, --non-interactive        fail instead of asking for a password
  -p, --prompt=PROMPT          ask with PROMPT; %H, %h, %p, %U, %u, and %% are
                                 replaced
  -S, --stdin                  read the password from standard input
  -A, --askpass                let the program in SUDO_ASKPASS ask for the password
  -B, --bell                   ring the bell with the prompt
  -h, --host=HOST              with -l, list the rules for HOST
      --help                   show this help and exit; so does -h alone
  -V, --version                show version information and exit
      --                       end the options
";
pub const USAGE: &str = "\
usage: sudo [-ABbEHnPS] [-kN] [-C num] [-D directory] [-g group] [-p prompt] [-R directory] [-T timeout] [-u user] [VAR=value] [-i | -s] [command [arg ...]]
usage: sudo -e [-ABkNnS] [-C num] [-g group] [-p prompt] [-T timeout] [-u user] file ...
usage: sudo -l [-ABkNnS] [-g group] [-h host] [-p prompt] [-U user] [-u user] [command [arg ...]]
usage: sudo -v [-ABkNnS] [-p prompt] | -h | -K | -k | -V
";

pub const EDIT_HELP: &str = "\
Usage: sudoedit [OPTION]... FILE...
Edit each FILE as another user, root by default, if /etc/sudoers allows it. The
editor runs with your own rights on copies, and what changed is written back. It
is the one that SUDO_EDITOR, VISUAL, or EDITOR names, or else the first one in
the policy's editor setting.

  -u, --user=USER              open the files as USER, a name or #UID
  -g, --group=GROUP            open them with the primary group GROUP, a name or
                                 #GID
  -C, --close-from=NUM         close the descriptors from NUM up for the editor,
                                 if allowed, and not those from the policy's
                                 limit up
  -T, --command-timeout=TIME   end the editor after TIME, if allowed, and leave
                                 the files as they are
  -k, --reset-timestamp        ignore a remembered authentication
  -N, --no-update              do not remember this authentication
  -n, --non-interactive        fail instead of asking for a password
  -p, --prompt=PROMPT          ask with PROMPT; %H, %h, %p, %U, %u, and %% are
                                 replaced
  -S, --stdin                  read the password from standard input
  -A, --askpass                let the program in SUDO_ASKPASS ask for the password
  -B, --bell                   ring the bell with the prompt
  -h, --help                   show this help and exit
  -V, --version                show version information and exit
      --                       end the options
";
pub const EDIT_USAGE: &str = "\
usage: sudoedit [-ABkNnS] [-C num] [-g group] [-p prompt] [-T timeout] [-u user] file ...
usage: sudoedit -h | -V
";
/// The options of sudo that sudoedit has too.
const EDIT: &[&str] = &[
    "askpass",
    "bell",
    "chdir",
    "chroot",
    "close-from",
    "command-timeout",
    "group",
    "help",
    "host",
    "no-update",
    "non-interactive",
    "prompt",
    "reset-timestamp",
    "stdin",
    "user",
    "version",
];

const SPECS: &[Spec] = &[
    Spec::new("askpass", Some('A'), Arg::Flag),
    Spec::new("background", Some('b'), Arg::Flag),
    Spec::new("bell", Some('B'), Arg::Flag),
    Spec::new("chdir", Some('D'), Arg::Required),
    Spec::new("chroot", Some('R'), Arg::Required),
    Spec::new("close-from", Some('C'), Arg::Required),
    Spec::new("command-timeout", Some('T'), Arg::Required),
    Spec::new("edit", Some('e'), Arg::Flag),
    Spec::new("group", Some('g'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("host", Some('h'), Arg::Required),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("login", Some('i'), Arg::Flag),
    Spec::new("no-update", Some('N'), Arg::Flag),
    Spec::new("non-interactive", Some('n'), Arg::Flag),
    Spec::new("other-user", Some('U'), Arg::Required),
    Spec::short_only("preserve-env", 'E'),
    Spec::new("preserve-env", None, Arg::Optional),
    Spec::new("preserve-groups", Some('P'), Arg::Flag),
    Spec::new("prompt", Some('p'), Arg::Required),
    Spec::new("remove-timestamp", Some('K'), Arg::Flag),
    Spec::new("reset-timestamp", Some('k'), Arg::Flag),
    Spec::new("set-home", Some('H'), Arg::Flag),
    Spec::new("shell", Some('s'), Arg::Flag),
    Spec::new("stdin", Some('S'), Arg::Flag),
    Spec::new("user", Some('u'), Arg::Required),
    Spec::new("validate", Some('v'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Run,
    /// Edit the files that `Request::command` names.
    Edit,
    List,
    Validate,
    /// -k without a command.
    Reset,
    /// -K
    Remove,
    Help,
    Version,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shell {
    /// -i
    Login,
    /// -s
    Caller,
}

#[derive(Debug, Clone)]
pub struct Request {
    pub mode: Mode,
    pub user: Option<OsString>,
    pub group: Option<OsString>,
    pub other: Option<OsString>,
    pub host: Option<OsString>,
    pub prompt: Option<OsString>,
    pub shell: Option<Shell>,
    /// -E
    pub preserve: bool,
    /// The names of --preserve-env.
    pub keep: Vec<Vec<u8>>,
    /// The VAR=VALUE words.
    pub set: Vec<(Vec<u8>, Vec<u8>)>,
    pub set_home: bool,
    pub preserve_groups: bool,
    /// -C
    pub close_from: Option<u32>,
    /// -D
    pub directory: Option<OsString>,
    /// -R
    pub chroot: Option<OsString>,
    /// -T, in seconds.
    pub timeout: Option<u32>,
    pub background: bool,
    pub bell: bool,
    pub stdin: bool,
    /// Whether a program asks for the password.
    pub askpass: bool,
    pub non_interactive: bool,
    pub no_update: bool,
    /// -k with a command.
    pub fresh: bool,
    /// -ll
    pub long: bool,
    /// sudo was asked to run sudoedit, which needs no sudo in front of it.
    pub indirect: bool,
    /// There is no command, which is a mistake unless the policy has
    /// `shell_noargs`.
    pub bare: bool,
    pub command: Vec<OsString>,
}
/// What is wrong with such a call.
pub const BARE: &str = "a command is required";

/// Why a command line is not used.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Show the usage too.
    Usage(OsString),
    /// The option, or its value, is no use.
    Option(String),
}
fn usage<T>(why: impl Into<OsString>) -> Result<T, Refusal> {
    Err(Refusal::Usage(why.into()))
}

/// `NAME=VALUE`, where NAME could be a variable's.
fn assignment(word: &OsStr) -> Option<(Vec<u8>, Vec<u8>)> {
    let word = word.as_bytes();
    let at = word.iter().position(|&b| b == b'=').filter(|&at| at > 0)?;
    let name = &word[..at];
    (!name.contains(&b'/')).then(|| (name.to_vec(), word[at + 1..].to_vec()))
}

/// Read the arguments of sudo, or with `edit` those of sudoedit.
pub fn parse(args: &[OsString], edit: bool) -> Result<Request, Refusal> {
    let own = |spec: &&Spec| !edit || EDIT.contains(&spec.name());
    let specs: Vec<Spec> = SPECS.iter().filter(own).copied().collect();
    let mut seen: Vec<(&'static str, Option<OsString>)> = Vec::new();
    let mut set = Vec::new();
    let mut rest = args;
    // Variables and options may alternate, and -- ends both.
    let command = loop {
        if args == ["-h"] {
            seen.push(("help", None));
            break &[][..];
        }
        let parsed = bu_opt::parse_native(&specs, rest, true, |_| false).map_err(Refusal::Usage)?;
        for option in parsed.options {
            seen.push((option.name, option.value.map(OsStr::to_owned)));
        }
        let left = &rest[rest.len() - parsed.operands.len()..];
        let ended = rest[..rest.len() - left.len()]
            .last()
            .is_some_and(|word| word == "--");
        match left.first().and_then(|word| assignment(word)) {
            Some(pair) if !ended => set.push(pair),
            _ => break left,
        }
        rest = &left[1..];
    };

    let has = |name| seen.iter().any(|(own, _)| *own == name);
    let value = |name| {
        let mut found = seen.iter().filter(|(own, _)| *own == name);
        let first = found.next().and_then(|(_, value)| value.clone());
        // A script that passes on its input must not let it override a value.
        if found.next().is_some() {
            return usage(format!("the --{name} option may be given only once"));
        }
        Ok(first)
    };
    if has("no-update") && (has("reset-timestamp") || has("remove-timestamp")) {
        return usage("only one of the -K, -k, and -N options may be specified");
    }
    let shell = match (has("login"), has("shell")) {
        (true, true) => return usage("you may not specify both the -i and -s options"),
        (true, _) => Some(Shell::Login),
        (_, true) => Some(Shell::Caller),
        _ => None,
    };
    let mut command = command.to_vec();
    let edits = edit || has("edit");
    if edits && !set.is_empty() {
        return usage("you may not specify environment variables in edit mode");
    }
    // As in the original, sudoedit is no command, and its path is its name.
    let named =
        |word: &OsString| word.as_bytes().rsplit(|&b| b == b'/').next() == Some(b"sudoedit");
    let indirect = !edits
        && shell.is_none()
        && !["list", "validate", "help", "version", "remove-timestamp"]
            .iter()
            .any(|name| has(name))
        && command.first().is_some_and(named);
    if indirect {
        command.remove(0);
        set.clear();
    }
    let runs = !command.is_empty() || shell.is_some();
    let single = [
        "help",
        "version",
        "remove-timestamp",
        "list",
        "validate",
        "login",
        "shell",
    ];
    let mode = if has("edit") && single.iter().any(|name| has(name)) {
        return usage(
            "only one of the -e, -h, -i, -K, -l, -s, -v, and -V options may be specified",
        );
    } else if has("help") {
        Mode::Help
    } else if has("version") {
        Mode::Version
    } else if has("remove-timestamp") {
        // As in the original, what says how to ask does no harm where nobody asks.
        let idle = ["askpass", "bell", "prompt", "remove-timestamp", "reset-timestamp", "stdin"];
        if seen.iter().any(|(name, _)| !idle.contains(name)) || runs || !set.is_empty() {
            return usage("the -K option may not be used with a command or another option");
        }
        Mode::Remove
    } else if has("list") && has("validate") {
        return usage("you may not specify both the -l and -v options");
    } else if has("list") {
        if shell.is_some() {
            return usage("you may not specify a shell with the -l option");
        }
        if !runs && (has("user") || has("group")) {
            return usage("the -u and -g options need a command with the -l option");
        }
        Mode::List
    } else if has("validate") {
        if runs {
            return usage("the -v option takes no command");
        }
        Mode::Validate
    } else if edits || indirect {
        Mode::Edit
    } else if has("reset-timestamp") && !runs {
        Mode::Reset
    } else {
        Mode::Run
    };
    if matches!(mode, Mode::List | Mode::Validate) && !set.is_empty() {
        return usage("environment variables may be set only when running a command");
    }
    if matches!(mode, Mode::List | Mode::Validate | Mode::Reset) || edits {
        for name in [
            "background",
            "chdir",
            "close-from",
            "preserve-env",
            "preserve-groups",
            "set-home",
        ] {
            if has(name) && !(edits && ["chdir", "close-from"].contains(&name)) {
                return usage(format!(
                    "the --{name} option may be used only when running a command"
                ));
            }
        }
    }
    let mut keep = Vec::new();
    for (_, list) in seen.iter().filter(|(name, _)| *name == "preserve-env") {
        let list = list.clone().unwrap_or_default().into_vec();
        keep.extend(
            list.split(|&b| b == b',')
                .filter(|name| !name.is_empty())
                .map(<[u8]>::to_vec),
        );
    }
    if keep.iter().any(|name| name.contains(&b'=')) {
        return usage("invalid environment variable name");
    }
    let request = Request {
        mode,
        user: value("user")?,
        group: value("group")?,
        other: value("other-user")?,
        host: value("host")?,
        prompt: value("prompt")?,
        shell,
        preserve: seen
            .iter()
            .any(|(name, list)| *name == "preserve-env" && list.is_none()),
        keep,
        set,
        set_home: has("set-home"),
        preserve_groups: has("preserve-groups"),
        close_from: match value("close-from")? {
            None => None,
            Some(text) => match text.to_str().and_then(bu_sudoers::descriptor) {
                Some(lowest) => Some(lowest),
                None => {
                    return usage("the argument to -C must be a number greater than or equal to 3")
                }
            },
        },
        directory: value("chdir")?,
        chroot: match value("chroot")? {
            Some(root) if root.is_empty() => {
                return usage("the --chroot option needs a directory");
            }
            root => root,
        },
        timeout: match value("command-timeout")? {
            None => None,
            Some(text) => match text.to_str().and_then(bu_sudoers::seconds) {
                Some(seconds) => Some(seconds),
                None => {
                    let text = text.to_string_lossy();
                    return Err(Refusal::Option(format!("{text}: invalid timeout value")));
                }
            },
        },
        background: has("background"),
        bell: has("bell"),
        stdin: has("stdin"),
        askpass: has("askpass"),
        non_interactive: has("non-interactive"),
        no_update: has("no-update"),
        fresh: has("reset-timestamp"),
        long: seen.iter().filter(|(name, _)| *name == "list").count() > 1,
        indirect,
        bare: mode == Mode::Run && !runs,
        command,
    };
    if request.askpass && request.stdin {
        return usage("the -A and -S options may not be used together");
    }
    for (name, letter) in [("chdir", 'D'), ("chroot", 'R')] {
        if has(name) && mode == Mode::Edit {
            let why = format!("you are not permitted to use the -{letter} option with sudoedit");
            return Err(Refusal::Option(why));
        }
    }
    match mode {
        Mode::Edit if !runs => return usage("a file is required"),
        Mode::Help | Mode::Version | Mode::List => {}
        _ if request.other.is_some() => {
            return usage("the -U option may only be used with the -l option");
        }
        _ if request.host.is_some() => {
            return usage("a remote host may only be specified when listing privileges");
        }
        _ => {}
    }
    if request.preserve && shell == Some(Shell::Login) {
        return usage("you may not specify both the -i and -E options");
    }
    Ok(request)
}

/// The words as one shell command that gives the shell the same words. sudo(8)
/// leaves `$` to the shell, so variables expand there.
pub fn escaped(words: &[OsString]) -> OsString {
    let mut line = Vec::new();
    for (i, word) in words.iter().enumerate() {
        if i > 0 {
            line.push(b' ');
        }
        if word.is_empty() {
            line.extend(b"''");
        }
        for &byte in word.as_bytes() {
            match byte {
                // A backslash and a line end would vanish together.
                b'\n' => line.extend(b"'\n'"),
                b'_' | b'-' | b'$' | 0x80.. => line.push(byte),
                _ if byte.is_ascii_alphanumeric() => line.push(byte),
                _ => line.extend([b'\\', byte]),
            }
        }
    }
    OsString::from_vec(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }
    fn parse(args: &[OsString]) -> Result<Request, Refusal> {
        super::parse(args, false)
    }

    #[test]
    fn options_end_at_the_command() {
        let request = parse(&words(&[
            "-nu", "ub", "A=1", "-g", "#5", "B=", "ls", "-l", "C=2",
        ]))
        .unwrap();
        assert_eq!((request.mode, request.non_interactive), (Mode::Run, true));
        assert_eq!(request.user.unwrap(), "ub");
        assert_eq!(request.group.unwrap(), "#5");
        assert_eq!(
            request.set,
            [(b"A".to_vec(), b"1".to_vec()), (b"B".to_vec(), Vec::new())]
        );
        assert_eq!(request.command, words(&["ls", "-l", "C=2"]));
        // Behind -- an assignment is the command's name, and so is a path.
        assert_eq!(
            parse(&words(&["--", "A=1"])).unwrap().command,
            words(&["A=1"])
        );
        assert_eq!(
            parse(&words(&["/a=b/c"])).unwrap().command,
            words(&["/a=b/c"])
        );
        let kept = parse(&words(&["--preserve-env=A,B", "--preserve-env=C", "x"])).unwrap();
        assert!(!kept.preserve && kept.keep == [b"A", b"B", b"C"]);
    }

    #[test]
    fn modes_and_conflicts() {
        let mode = |args: &[&str]| parse(&words(args)).map(|request| request.mode);
        assert!(parse(&words(&["-n"])).unwrap().bare && parse(&words(&[])).unwrap().bare);
        assert_eq!(parse(&words(&["-T1m", "ls"])).unwrap().timeout, Some(60));
        assert!(matches!(mode(&["-T", "x", "ls"]), Err(Refusal::Option(_))));
        assert_eq!(mode(&["-h"]), Ok(Mode::Help));
        assert_eq!(mode(&["-k"]), Ok(Mode::Reset));
        assert_eq!(mode(&["-k", "ls"]), Ok(Mode::Run));
        assert_eq!(mode(&["-K"]), Ok(Mode::Remove));
        assert_eq!(mode(&["-Nnv"]), Ok(Mode::Validate));
        assert!(parse(&words(&["-ll"])).unwrap().long);
        for bad in [
            &["-u", "a", "-u", "b", "ls"][..],
            &["-K", "ls"],
            &["-is"],
            &["-l", "-v"],
            &["-v", "ls"],
            &["-U", "a", "ls"],
            &["-h", "box", "ls"],
            &["-iE"],
            &["--preserve-env=A=1", "ls"],
        ] {
            assert!(matches!(mode(bad), Err(Refusal::Usage(_))), "{bad:?}");
        }
    }

    #[test]
    fn files_to_edit() {
        let got = |args: &[&str], edit| {
            let request = super::parse(&words(args), edit).ok()?;
            Some((request.mode, request.indirect, request.command))
        };
        let files = |indirect| Some((Mode::Edit, indirect, words(&["a", "-n"])));
        assert_eq!(got(&["-kn", "a", "-n"], true), files(false));
        assert_eq!(got(&["-ek", "a", "-n"], false), files(false));
        assert_eq!(
            got(&["-b", "A=1", "sudoedit", "a", "-n"], false),
            files(true)
        );
        assert_eq!(got(&["/x/sudoedit", "a", "-n"], false), files(true));
        assert_eq!(got(&["-l", "sudoedit", "a"], false).unwrap().0, Mode::List);
        assert_eq!(got(&["-h"], true).unwrap().0, Mode::Help);
        for bad in [
            &["-e"][..],
            &["-es", "a"],
            &["-el", "a"],
            &["-eE", "a"],
            &["-e", "A=1", "a"],
            &["sudoedit"],
        ] {
            assert_eq!(got(bad, false), None, "{bad:?}");
        }
        for bad in [
            &[][..],
            &["-s", "a"],
            &["-e", "a"],
            &["-K"],
            &["A=1", "a"],
            &["-h", "box", "a"],
        ] {
            assert_eq!(got(bad, true), None, "{bad:?}");
        }
    }

    #[test]
    fn options_of_a_run_need_one() {
        let mode = |args: &[&str]| parse(&words(args)).map(|request| request.mode);
        for option in ["-b", "-D/", "-E", "--preserve-env=A", "-H", "-P"] {
            for other in ["-l", "-v", "-k"] {
                let got = mode(&[other, option]);
                assert!(matches!(got, Err(Refusal::Usage(_))), "{other} {option}");
            }
            assert_eq!(mode(&["-k", option, "ls"]), Ok(Mode::Run));
        }
        let listing = ["-lknSB", "-h", "b", "-p", "c", "-U", "d"];
        assert_eq!(mode(&listing), Ok(Mode::List));
        assert_eq!(mode(&["-lN", "-g", "a", "-u", "e", "ls"]), Ok(Mode::List));
        assert_eq!(mode(&["-vknSB", "-p", "c"]), Ok(Mode::Validate));
        for refused in [&["-l", "-u", "e"][..], &["-l", "-g", "a"], &["-kN", "ls"], &["-KN"]] {
            let got = mode(refused);
            assert!(matches!(got, Err(Refusal::Usage(_))), "{refused:?}");
        }
    }

    #[test]
    fn shells_read_the_same_words_back() {
        let line = escaped(&[
            "a-b_1".into(),
            "x y;'\"`(".into(),
            "$HOME".into(),
            "".into(),
            "l\nm".into(),
            OsString::from_vec(b"\xff\xc3\xa9".to_vec()),
        ]);
        assert_eq!(
            line.as_bytes(),
            b"a-b_1 x\\ y\\;\\'\\\"\\`\\( $HOME '' l'\n'm \xff\xc3\xa9"
        );
    }
}
