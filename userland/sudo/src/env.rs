//! The command's environment, sudoers(5), "Command environment".
use super::request::{Request, Shell};
use bu_accounts::Account;
use bu_login::launch::Env;
use bu_sudoers::{listed, Defaults};
use std::{
    ffi::{OsStr, OsString},
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::Path,
};

const PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// Whether a variable of the caller's has a harmless value.
fn safe(defaults: &Defaults, name: &[u8], value: &[u8]) -> bool {
    if name == b"TZ" {
        let path = value.strip_prefix(b":").unwrap_or(value);
        let parent = path.split(|&b| b == b'/').any(|part| part == b"..");
        return !parent
            && (!path.starts_with(b"/") || path.starts_with(b"/usr/share/zoneinfo/"))
            && value.iter().all(u8::is_ascii_graphic)
            && value.len() < 4096;
    }
    // A pattern with `=` is for the name and the value.
    let named = |value| listed(defaults.env_check.iter().map(Vec::as_slice), name, value);
    !(named(b"") || named(value))
        || !value
            .iter()
            .any(|b| b"%/".contains(b) || b.is_ascii_control())
}
/// Whether a variable is none of those that no command gets, unless the caller may choose freely.
fn harmless(defaults: &Defaults, name: &[u8], value: &[u8]) -> bool {
    !listed(defaults.env_delete.iter().map(Vec::as_slice), name, b"")
        && !value.starts_with(b"()")
        && safe(defaults, name, value)
}

pub struct Scene<'a> {
    pub request: &'a Request,
    pub defaults: &'a Defaults,
    /// Whether the rule lets the caller choose variables.
    pub free: bool,
    pub caller: &'a Account,
    pub target: &'a Account,
    /// The shell of -i or -s.
    pub shell: &'a OsStr,
    pub path: &'a OsStr,
    pub args: &'a [OsString],
    pub tty: Option<&'a str>,
}

/// The PATH to search for a command: the policy's, or else the caller's.
pub fn search_path(defaults: &Defaults) -> OsString {
    match &defaults.secure_path {
        Some(path) => OsStr::from_bytes(path).to_owned(),
        None => std::env::var_os("PATH").unwrap_or_else(|| PATH.into()),
    }
}

/// The variables of a file that `env_file` or `restricted_env_file` names, one
/// on each line. A file that somebody else could have written is not read.
fn file(path: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let place = Path::new(OsStr::from_bytes(path));
    if matches!(place.metadata(), Err(e) if e.kind() == io::ErrorKind::NotFound) {
        return Vec::new();
    }
    match bu_sudoers::trusted(place, false) {
        Ok(text) => variables(&text),
        Err(why) => {
            super::say(&[path, why.as_bytes()]);
            Vec::new()
        }
    }
}
/// `NAME=VALUE`, with `export` in front or without. One pair of quotes around a
/// value goes, and nothing else in it means anything. The first line for a name
/// counts.
fn variables(text: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut found: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for line in text.split(|&b| b == b'\n') {
        let line = line.split(|&b| b == b'#').next().unwrap_or_default();
        let line = line.trim_ascii();
        let bare = line
            .strip_prefix(b"export")
            .filter(|rest| rest.first().is_some_and(u8::is_ascii_whitespace));
        let line = bare.map_or(line, <[u8]>::trim_ascii_start);
        let Some(at) = line.iter().position(|&b| b == b'=').filter(|&at| at > 0) else {
            continue;
        };
        let (name, value) = (&line[..at], &line[at + 1..]);
        let value = match value {
            [first @ (b'"' | b'\''), inner @ .., last] if first == last => inner,
            _ => value,
        };
        if !value.contains(&0) && !found.iter().any(|(own, _)| own == name) {
            found.push((name.to_vec(), value.to_vec()));
        }
    }
    found
}

/// The environment, or what the caller may not do.
pub fn build(
    scene: &Scene,
    inherited: impl Iterator<Item = (OsString, OsString)>,
) -> Result<Env, Vec<u8>> {
    let Scene {
        request,
        defaults,
        free,
        caller,
        target,
        ..
    } = *scene;
    if request.preserve && !free {
        return Err(b"sorry, you are not allowed to preserve the environment".to_vec());
    }
    let login = request.shell == Some(Shell::Login);
    let reset = login || (defaults.env_reset && !request.preserve);
    let inherited: Env = inherited.collect();
    let keeps = |name: &[u8], value: &[u8]| {
        defaults.keeps(name, value)
            && safe(defaults, name, value)
            && !listed([&b"LD_*"[..]], name, b"")
    };

    // Whether a variable gets through without being asked for.
    let passes = |name: &[u8], value: &[u8]| {
        if reset { keeps(name, value) } else { harmless(defaults, name, value) }
    };

    let mut env: Env = inherited
        .iter()
        .filter(|(name, value)| passes(name.as_bytes(), value.as_bytes()))
        .map(|(name, value)| (name.clone(), value.clone()))
        .collect();

    // What describes the target. env_keep can hold on to the caller's values.
    let kept = |names: &[&str]| {
        !login
            && names.iter().any(|name| {
                let value = inherited.get(OsStr::new(name));
                reset && value.is_some_and(|value| keeps(name.as_bytes(), value.as_bytes()))
            })
    };
    let mut put = |name: &str, value: &str| env.insert(name.into(), value.into());
    let set_home = request.set_home
        || defaults.always_set_home
        || defaults.set_home && request.shell == Some(Shell::Caller);
    if set_home || (reset && !kept(&["HOME"])) {
        put("HOME", &target.home);
    }
    if !kept(&["LOGNAME", "USER"]) {
        let own = if login || defaults.set_logname {
            target
        } else {
            caller
        };
        put("LOGNAME", &own.name);
        put("USER", &own.name);
    }
    if reset {
        if !kept(&["MAIL"]) {
            put("MAIL", &format!("/var/mail/{}", target.name));
        }
        if !kept(&["SHELL"]) {
            put("SHELL", &target.shell);
        }
    }
    if request.shell.is_some() {
        env.insert("SHELL".into(), scene.shell.to_owned());
    }
    // One of these two names without the other would contradict it.
    for (one, other) in [("LOGNAME", "USER"), ("USER", "LOGNAME")] {
        if let (Some(value), None) = (
            env.get(OsStr::new(one)).cloned(),
            env.get(OsStr::new(other)),
        ) {
            env.insert(other.into(), value);
        }
    }

    // What the caller asks for by name.
    let named = request.keep.iter().filter_map(|name| {
        let value = inherited.get(OsStr::from_bytes(name))?;
        Some((name.clone(), value.as_bytes().to_vec()))
    });
    let mut refused: Vec<Vec<u8>> = Vec::new();
    let mut own_path = false;
    for (name, value) in named.chain(request.set.iter().cloned()) {
        // The caller may set what would get through, but not the PATH of the policy.
        let fixed = name == b"PATH" && defaults.secure_path.is_some();
        let own = passes(&name, &value) && !listed([&b"LD_*"[..]], &name, b"");
        if !free && (fixed || !own) {
            refused.push(name);
            continue;
        }
        own_path |= free && name == b"PATH";
        env.insert(OsString::from_vec(name), OsString::from_vec(value));
    }
    if !refused.is_empty() {
        let mut why =
            b"sorry, you are not allowed to set the following environment variables: ".to_vec();
        why.extend(refused.join(&b", "[..]));
        return Err(why);
    }
    if free {
        if let Some(prompt) = inherited.get(OsStr::new("SUDO_PS1")) {
            env.insert("PS1".into(), prompt.clone());
        }
    }
    if let Some(path) = defaults.secure_path.as_ref().filter(|_| !own_path) {
        env.insert("PATH".into(), OsStr::from_bytes(path).to_owned());
    }
    // The files add what is not there yet. As in the original, a TERM is.
    env.entry("TERM".into()).or_insert_with(|| "unknown".into());
    let named = |path: &Option<Vec<u8>>| path.as_deref().map(file).unwrap_or_default();
    let restricted = named(&defaults.restricted_env_file).into_iter();
    let restricted = restricted.filter(|(name, value)| passes(name, value));
    for (name, value) in restricted.chain(named(&defaults.env_file)) {
        let name = OsString::from_vec(name);
        env.entry(name).or_insert_with(|| OsString::from_vec(value));
    }
    env.entry("PATH".into()).or_insert_with(|| PATH.into());

    let mut command = scene.path.as_bytes().to_vec();
    for arg in scene.args {
        command.push(b' ');
        command.extend(arg.as_bytes());
    }
    command.truncate(4096);
    env.insert("SUDO_COMMAND".into(), OsString::from_vec(command));
    let mut put = |name: &str, value: String| env.insert(name.into(), value.into());
    put("SUDO_USER", caller.name.clone());
    put("SUDO_UID", caller.uid.to_string());
    put("SUDO_GID", caller.gid.to_string());
    put("SUDO_HOME", caller.home.clone());
    env.remove(OsStr::new("SUDO_TTY"));
    if let Some(tty) = scene.tty {
        env.insert("SUDO_TTY".into(), format!("/dev/{tty}").into());
    }
    Ok(env)
}

/// Whether the command gets a variable that the modules of PAM set, from its name, its value, and
/// whether `build` has one of that name. What the policy sets on purpose stays, and so does what the
/// caller may keep. The modules fill in the rest, but nothing that sudo takes out.
pub fn modules<'a>(request: &Request, defaults: &'a Defaults) -> impl Fn(&OsStr, &OsStr, bool) -> bool + 'a {
    let reset = request.shell == Some(Shell::Login) || (defaults.env_reset && !request.preserve);
    move |name, value, is_there| {
        let own = std::env::var_os(name);
        let name = name.as_bytes();
        // These say who ran the command, and a missing one says something too.
        if matches!(name, b"SUDO_COMMAND" | b"SUDO_USER" | b"SUDO_UID" | b"SUDO_GID" | b"SUDO_HOME" | b"SUDO_TTY")
            || !harmless(defaults, name, value.as_bytes())
        {
            return false;
        }
        let is_set = matches!(name, b"HOME" | b"USER" | b"LOGNAME" | b"SHELL" | b"MAIL")
            || name == b"PATH" && defaults.secure_path.is_some();
        let is_kept = || own.is_some_and(|value| match reset {
            true => defaults.keeps(name, value.as_bytes()),
            false => !listed(defaults.env_delete.iter().map(Vec::as_slice), name, b""),
        });
        !is_there || !is_set && !is_kept()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request;

    fn account(name: &str, uid: u32) -> Account {
        Account {
            name: name.into(),
            uid,
            gid: uid,
            gecos: String::new(),
            home: format!("/home/{name}"),
            shell: "/bin/sh".into(),
            groups: vec![uid],
        }
    }
    fn run(args: &[&str], free: bool, edit: impl FnOnce(&mut Defaults)) -> Result<String, String> {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let request = request::parse(&args, false).unwrap();
        let mut defaults = Defaults::default();
        defaults.secure_path = Some(b"/secure".to_vec());
        edit(&mut defaults);
        let (caller, target) = (account("ua", 2001), account("ub", 2002));
        let scene = Scene {
            request: &request,
            defaults: &defaults,
            free,
            caller: &caller,
            target: &target,
            shell: OsStr::new("/bin/ash"),
            path: OsStr::new("/bin/x"),
            args: &["a b".into()],
            tty: None,
        };
        let inherited = [
            ("PATH", "/evil"),
            ("TERM", "xterm"),
            ("HOME", "/home/ua"),
            ("USER", "ua"),
            ("LANG", "a/b"),
            ("LC_ALL", "C"),
            ("TZ", "../x"),
            ("LD_PRELOAD", "/evil.so"),
            ("FN", "() { :; }"),
            ("EDITOR", "ed"),
            ("SUDO_USER", "root"),
            ("SUDO_TTY", "/dev/x"),
        ];
        let env = build(
            &scene,
            inherited
                .iter()
                .map(|(name, value)| (name.into(), value.into())),
        )
        .map_err(|why| String::from_utf8(why).unwrap())?;
        let shown = |(name, value): (&OsString, &OsString)| {
            let name = name.to_str().unwrap();
            let fixed = [
                "SUDO_COMMAND",
                "SUDO_GID",
                "SUDO_HOME",
                "SUDO_UID",
                "SUDO_USER",
            ];
            (!fixed.contains(&name)).then(|| format!("{name}={}", value.to_str().unwrap()))
        };
        assert_eq!(env[OsStr::new("SUDO_USER")], "ua");
        assert_eq!(env[OsStr::new("SUDO_COMMAND")], "/bin/x a b");
        Ok(env.iter().filter_map(shown).collect::<Vec<_>>().join(" "))
    }

    #[test]
    fn a_reset_environment_is_the_targets() {
        let reset = "HOME=/home/ub LC_ALL=C LOGNAME=ub MAIL=/var/mail/ub PATH=/secure SHELL=/bin/sh TERM=xterm USER=ub";
        assert_eq!(run(&["x"], false, |_| {}).unwrap(), reset);
        assert_eq!(
            run(&["-i"], false, |d| d.env_reset = false).unwrap(),
            reset.replace("/bin/sh", "/bin/ash")
        );
        let kept = run(&["x"], false, |d| {
            d.env_keep = vec![b"HOME".to_vec(), b"USER".to_vec(), b"LD_*".to_vec()]
        });
        assert_eq!(kept.unwrap(), "HOME=/home/ua LC_ALL=C LOGNAME=ua MAIL=/var/mail/ub PATH=/secure SHELL=/bin/sh TERM=xterm USER=ua");
        // What env_check names stays as well, if its value is harmless.
        let checked = |names: &[&str]| {
            let names = names.iter().map(|name| name.as_bytes().to_vec()).collect();
            run(&["x"], false, |d| d.env_check = names).unwrap()
        };
        assert!(checked(&["EDITOR", "LANG", "FN"]).starts_with("EDITOR=ed HOME="));
        assert!(checked(&[]).contains("TERM=unknown"));
        // A pattern for a value holds that to the same.
        let odd = checked(&["LANG=a*", "EDITOR=e*"]);
        assert!(odd.contains("EDITOR=ed") && !odd.contains("LANG="), "{odd}");
        // Without a reset only dangerous variables go.
        let all = run(&["x"], false, |d| d.env_reset = false).unwrap();
        assert_eq!(
            all,
            "EDITOR=ed HOME=/home/ua LC_ALL=C LOGNAME=ub PATH=/secure TERM=xterm USER=ub"
        );
        assert_eq!(run(&["-E", "x"], true, |_| {}).unwrap(), all);
        assert!(run(&["-EH", "x"], true, |_| {})
            .unwrap()
            .contains("HOME=/home/ub"));
        let own = run(&["x"], false, |d| d.set_logname = false).unwrap();
        assert!(
            own.contains("LOGNAME=ua") && own.contains("USER=ua"),
            "{own}"
        );
    }

    #[test]
    fn the_modules_fill_in_what_the_policy_leaves() {
        let request = request::parse(&["x".into()], false).unwrap();
        let mut defaults = Defaults::default();
        for secure in [None, Some(b"/secure".to_vec())] {
            defaults.secure_path = secure;
            let all = modules(&request, &defaults);
            let gets = |name: &OsStr, is_there| all(name, OsStr::new("x"), is_there);
            for name in ["HOME", "USER", "LOGNAME", "SHELL", "MAIL"] {
                assert!(!gets(OsStr::new(name), true) && gets(OsStr::new(name), false), "{name}");
            }
            assert!(!gets(OsStr::new("SUDO_USER"), true) && !gets(OsStr::new("SUDO_TTY"), false));
            assert!(gets(OsStr::new("SUDO_ASKPASS"), false) && gets(OsStr::new("A_NAME_OF_NOBODY"), true));
            for (name, value) in [("LD_PRELOAD", "/x.so"), ("BASH_ENV", "/x"), ("PYTHONPATH", "/x"), ("CODE", "() { :; }"), ("LANG", "../x")] {
                assert!(!all(OsStr::new(name), OsStr::new(value), false), "{name}");
            }
        }
        assert!(!modules(&request, &defaults)(OsStr::new("PATH"), OsStr::new("/x"), true), "secure_path");
    }

    /// The original reads this text the same way.
    #[test]
    fn a_file_of_variables() {
        let text = b"# x\n A=1  \nexport B=\"two words\"\nexport\tC='c\"\nD = d\n=e\nF\n\
            G=a#b\nH=\"\"\nA=2\nI=$A \\n\n export J=x=y";
        let shown: Vec<_> = variables(text)
            .iter()
            .map(|(name, value)| format!("{}={}", name.escape_ascii(), value.escape_ascii()))
            .collect();
        assert_eq!(
            shown,
            [
                "A=1",
                "B=two words",
                "C=\\\'c\\\"",
                "D = d",
                "G=a",
                "H=",
                "I=$A \\\\n",
                "J=x=y"
            ]
        );
    }

    #[test]
    fn the_caller_names_variables_only_within_the_policy() {
        assert!(run(&["-E", "x"], false, |_| {})
            .unwrap_err()
            .ends_with("preserve the environment"));
        let why = run(
            &["--preserve-env=EDITOR,LC_ALL,NONE", "LD_PRELOAD=x", "x"],
            false,
            |_| {},
        )
        .unwrap_err();
        assert!(why.ends_with("variables: EDITOR, LD_PRELOAD"), "{why}");
        // A variable that the policy keeps may also be set, but not the PATH of secure_path.
        let set = run(&["LC_ALL=de", "x"], false, |_| {}).unwrap();
        assert!(
            set.contains("LC_ALL=de") && set.contains("PATH=/secure"),
            "{set}"
        );
        let why = run(&["LC_ALL=de", "PATH=/evil", "x"], false, |_| {}).unwrap_err();
        assert!(why.ends_with("variables: PATH"), "{why}");
        assert!(run(&["LANG=%s", "x"], false, |_| {}).is_err());
        let free = run(
            &["--preserve-env=EDITOR", "LD_PRELOAD=x", "PATH=/mine", "x"],
            true,
            |_| {},
        )
        .unwrap();
        assert!(
            free.starts_with("EDITOR=ed HOME=/home/ub LC_ALL=C LD_PRELOAD=x "),
            "{free}"
        );
        assert!(free.contains("PATH=/mine"), "{free}");
    }
}
