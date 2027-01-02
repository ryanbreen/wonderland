//! What -l prints.
use bu_sudoers::{
    date, escaped, written, Args, Command, Expression, Grant, Item, Options, Person, Policy, Runas,
    Scope, Spec, Tag, What, Who,
};
use std::os::{fd::AsFd, unix::ffi::OsStrExt};

/// The members of a list as text. An alias shows what it stands for.
fn who(items: &[Item<Who>], not: bool, out: &mut Vec<Vec<u8>>) {
    for item in items {
        let not = not != item.negated;
        match &item.value {
            Who::Alias(alias) => who(&alias.members, not, out),
            one => out.push(person(one, not)),
        }
    }
}
fn person(who: &Who, not: bool) -> Vec<u8> {
    let mut text = if not { b"!".to_vec() } else { Vec::new() };
    match who {
        Who::All => text.extend(b"ALL"),
        Who::Name(name) => text.extend(written(name)),
        Who::Id(id) => text.extend(format!("#{id}").bytes()),
        Who::Group(name) => text.extend(written(&[b"%", &name[..]].concat())),
        Who::GroupId(id) => text.extend(format!("%#{id}").bytes()),
        Who::Netgroup(name) => text.extend(written(&[b"+", &name[..]].concat())),
        Who::Alias(_) => {}
    }
    text
}
fn join(items: &[Item<Who>]) -> Vec<u8> {
    let mut out = Vec::new();
    who(items, false, &mut out);
    out.join(&b", "[..])
}

/// What has a backslash in the arguments of a command.
const SPECIAL: &[u8] = b",:=#";

fn commands(what: &What, not: bool, out: &mut Vec<Vec<u8>>) {
    if let What::Alias(alias) = what {
        for item in alias.members.iter() {
            commands(&item.value, not != item.negated, out);
        }
        return;
    }
    if let What::Digest(digests, inner) = what {
        let mut texts = Vec::new();
        commands(inner, not, &mut texts);
        let digests: Vec<_> = digests
            .iter()
            .map(|d| format!("{}:{}", d.name, d.text))
            .collect();
        let digests = digests.join(", ").into_bytes();
        out.extend(
            texts
                .iter()
                .map(|text| [&digests, &b" "[..], text].concat()),
        );
        return;
    }
    let mut text = if not { b"!".to_vec() } else { Vec::new() };
    match what {
        What::All => text.extend(b"ALL"),
        What::List => text.extend(b"list"),
        What::Path(_, args) | What::Match(_, args) => {
            text.extend(match what {
                What::Match(path, _) => path.text.clone(),
                What::Path(path, _) => escaped(path, b",:=# \t"),
                _ => Vec::new(),
            });
            text.extend(match args {
                Args::Any => Vec::new(),
                Args::None => b" \"\"".to_vec(),
                Args::Like(pattern) => escaped(&[b" ", &pattern[..]].concat(), SPECIAL),
                Args::Match(Expression { text, .. }) => [b" ", &text[..]].concat(),
            });
        }
        What::EditMatch(files) => {
            text.extend(b"sudoedit ");
            text.extend(&files.text);
        }
        What::Edit(files) => {
            text.extend(b"sudoedit");
            for file in files.iter().flatten() {
                text.push(b' ');
                text.extend(escaped(file, SPECIAL));
            }
            if files.as_ref().is_some_and(Vec::is_empty) {
                text.extend(b" \"\"");
            }
        }
        What::Alias(_) | What::Digest(..) => {}
    }
    out.push(text);
}
/// The names and the values of the options.
fn options(own: &Options) -> [(&'static str, &'static str, Option<Vec<u8>>); 5] {
    let time = |time: Option<i64>| time.map(|time| date(time).into_bytes());
    let timeout = own.timeout.filter(|seconds| *seconds > 0);
    [
        ("CHROOT", "Chroot", own.chroot.clone()),
        ("CWD", "Cwd", own.cwd.clone()),
        (
            "TIMEOUT",
            "Timeout",
            timeout.map(|seconds| seconds.to_string().into()),
        ),
        ("NOTBEFORE", "NotBefore", time(own.not_before)),
        ("NOTAFTER", "NotAfter", time(own.not_after)),
    ]
}
fn command(command: &Command) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    commands(&command.what, command.negated, &mut out);
    out
}

fn short(spec: &Spec, usual: Usual, out: &mut Vec<u8>) {
    let mut before: Option<&Command> = None;
    for own in &spec.commands {
        // Commands with the same runas list share a line.
        if before.is_some_and(|b| b.runas == own.runas) {
            out.extend(b", ");
        } else {
            out.extend(if before.is_some() {
                &b"\n    ("[..]
            } else {
                b"    ("
            });
            out.extend(runas(own.runas.as_deref(), usual));
            out.extend(b") ");
            before = None;
        }
        let shown = before.map(|before| options(&before.options));
        for (at, (name, _, value)) in options(&own.options).into_iter().enumerate() {
            let same = shown.as_ref().is_some_and(|shown| shown[at].2 == value);
            if let Some(value) = value.filter(|_| !same) {
                out.extend(name.bytes());
                out.push(b'=');
                out.extend(value);
                out.push(b' ');
            }
        }
        for (tag, on, off, _) in Tag::ALL {
            let now = own.tags.get(tag);
            if let Some(value) = now.filter(|_| now != before.and_then(|b| b.tags.get(tag))) {
                out.extend([off, on][usize::from(value)].bytes());
                out.extend(b": ");
            }
        }
        out.extend(command(own).join(&b", "[..]));
        before = Some(own);
    }
    out.push(b'\n');
}
/// The target of a rule that names none, and of one that names only groups, which is the caller.
#[derive(Clone, Copy)]
struct Usual<'a>(&'a [u8], &'a [u8]);

/// The users and the groups that the commands of a rule run as.
fn targets(runas: Option<&Runas>, usual: Usual) -> (Vec<u8>, Vec<u8>) {
    match runas {
        None => (usual.0.to_vec(), Vec::new()),
        Some(runas) if runas.users.is_empty() => (usual.1.to_vec(), join(&runas.groups)),
        Some(runas) => (join(&runas.users), join(&runas.groups)),
    }
}
fn runas(runas: Option<&Runas>, usual: Usual) -> Vec<u8> {
    let (mut text, groups) = targets(runas, usual);
    if !groups.is_empty() {
        text.extend(b" : ");
        text.extend(groups);
    }
    text
}

fn long<'a>(
    spec: &Spec,
    commands: impl Iterator<Item = &'a Command>,
    usual: Usual,
    out: &mut Vec<u8>,
) {
    let mut before: Option<&Command> = None;
    for own in commands {
        let same = before.is_some_and(|b| {
            (&b.runas, b.tags, &b.options) == (&own.runas, own.tags, &own.options)
        });
        if !same {
            out.extend(b"\nSudoers entry: ");
            out.extend(spec.file.as_os_str().as_bytes());
            out.push(b'\n');
            let (users, groups) = targets(own.runas.as_deref(), usual);
            for (name, list) in [("RunAsUsers", users), ("RunAsGroups", groups)] {
                if !list.is_empty() {
                    out.extend(format!("    {name}: ").bytes());
                    out.extend(list);
                    out.push(b'\n');
                }
            }
            let mut tags = Vec::new();
            let noexec_first = [0, 2, 1].into_iter().chain(3..Tag::ALL.len());
            for (tag, _, _, name) in noexec_first.map(|at| Tag::ALL[at]) {
                if let (Some(name), Some(on)) = (name, own.tags.get(tag)) {
                    tags.push(format!("{}{name}", if on { "" } else { "!" }));
                }
            }
            if !tags.is_empty() {
                out.extend(format!("    Options: {}\n", tags.join(", ")).bytes());
            }
            for (_, name, value) in options(&own.options) {
                if let Some(value) = value {
                    out.extend(format!("    {name}: ").bytes());
                    out.extend(value);
                    out.push(b'\n');
                }
            }
            out.extend(b"    Commands:\n");
        }
        for text in command(own) {
            out.push(b'\t');
            out.extend(text);
            out.push(b'\n');
        }
        before = Some(own);
    }
}

/// The Defaults entries for one target or one command, which hold only once
/// that is known.
fn narrow(policy: &Policy) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in &policy.settings {
        let (mark, list) = match &entry.scope {
            Scope::Runas(users) => (b'>', join(users)),
            Scope::Command(list) => {
                let mut texts = Vec::new();
                for item in list {
                    commands(&item.value, item.negated, &mut texts);
                }
                (b'!', texts.join(&b", "[..]))
            }
            _ => continue,
        };
        out.extend(b"    Defaults");
        out.push(mark);
        out.extend(list);
        out.push(b' ');
        let settings: Vec<_> = entry.settings.iter().map(|s| s.shown()).collect();
        out.extend(settings.join(&b", "[..]));
        out.push(b'\n');
    }
    out
}

/// The rules for this person as the caller, with root as the target. `usual` is
/// the target of a rule that names none.
pub fn rules(
    policy: &Policy,
    person: &Person,
    host: &[u8],
    usual: &[u8],
    verbose: bool,
    width: Option<usize>,
) -> Vec<u8> {
    let mut out = Vec::new();
    let nobody = Person::default();
    let on = [&person.name[..], b" on ", host, b":\n"].concat();
    let shown: Vec<_> = policy
        .settings
        .iter()
        .filter(|entry| !matches!(entry.scope, Scope::Runas(_)))
        .filter(|entry| policy.holds(entry, Some((person, &nobody))))
        .flat_map(|entry| &entry.settings)
        .map(|setting| setting.shown())
        .collect();
    if !shown.is_empty() {
        out.extend(b"Matching Defaults entries for ");
        out.extend(&on);
        out.extend(b"    ");
        out.extend(shown.join(&b", "[..]));
        out.extend(b"\n\n");
    }
    let narrow = narrow(policy);
    if !narrow.is_empty() {
        out.extend(b"Runas and Command-specific defaults for ");
        out.extend(&person.name);
        out.extend(b":\n");
        out.extend(narrow);
        out.push(b'\n');
    }
    let mut out = fold(out, width, 4);
    let mut rest = b"User ".to_vec();
    rest.extend(&person.name);
    rest.extend(b" may run the following commands on ");
    rest.extend(host);
    rest.extend(b":\n");
    let mut entries = Vec::new();
    let usual = Usual(usual, &person.name);
    for spec in policy.entries(person) {
        let mut spec = spec.clone();
        for at in 0..spec.commands.len() {
            spec.commands[at].tags = policy.tags(&spec, &spec.commands[at], person);
        }
        if verbose {
            long(&spec, spec.commands.iter(), usual, &mut entries);
        } else {
            short(&spec, usual, &mut rest);
        }
    }
    out.extend(fold([rest, entries].concat(), width, 8));
    out
}

/// Break the lines of a text at blanks before they pass the width of a terminal, and
/// indent what follows. As in the original, only a last part takes the last column, a
/// break can come right behind the blanks that a line starts with, and with a width that
/// leaves few columns nothing is broken.
fn fold(text: Vec<u8>, width: Option<usize>, indent: usize) -> Vec<u8> {
    let Some(width) = width.filter(|width| *width > indent + 20) else {
        return text;
    };
    let mut out = Vec::new();
    for line in text.split_inclusive(|&b| b == b'\n') {
        let (mut rest, mut room) = (line, width);
        let blank = |b: &u8| *b == b' ';
        while rest.trim_ascii_end().len() > room {
            let before = rest[..room].iter().rposition(blank);
            let after = || rest[room..].iter().position(blank).map(|at| room + at);
            let Some(at) = before.or_else(after) else {
                break;
            };
            out.extend(&rest[..at]);
            out.push(b'\n');
            out.extend(vec![b' '; indent]);
            let next = rest[at..].iter().position(|b| !blank(b));
            rest = &rest[at + next.unwrap_or(0)..];
            room = width - indent;
        }
        out.extend(rest);
    }
    out
}

/// The width that the caller sees what -l prints in, unless it goes to a pipe.
pub fn width() -> Option<usize> {
    use std::os::unix::fs::FileTypeExt;
    let out = std::io::stdout().as_fd().try_clone_to_owned().map(std::fs::File::from);
    let kind = out.and_then(|out| out.metadata()).map(|meta| meta.file_type());
    if kind.is_ok_and(|kind| kind.is_fifo() || kind.is_socket()) {
        return None;
    }
    let terminal = std::fs::File::open("/dev/tty").and_then(|tty| bu_sys::terminal::window_size(tty.as_fd()));
    let columns = || std::env::var("COLUMNS").ok()?.parse().ok();
    let shown = terminal.map(|size| usize::from(size.ws_col)).ok();
    Some(shown.filter(|width| *width > 0).or_else(columns).filter(|width| *width > 0).unwrap_or(80))
}

/// The one rule that allows a command, for -ll.
pub fn rule(grant: &Grant, usual: &[u8], caller: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let command = Command {
        tags: grant.tags,
        ..grant.command.clone()
    };
    long(grant.spec, std::iter::once(&command), Usual(usual, caller), &mut out);
    // The line that separates two rules.
    out.remove(0);
    out
}

/// Each line is the original's.
#[test]
fn listings_show_options_and_digests() {
    let zeros = "0".repeat(56);
    let text = format!(
        "ub ALL=(ALL) CWD=/tmp TIMEOUT=1m NOPASSWD: /n/id, /n/ls, TIMEOUT=2m /n/cat, (uc) /n/du, \
         CWD=* PASSWD: sha224:{zeros}, sha224 : {zeros} /n/df ^-h [a-z]$, \
         NOTAFTER=20990101000000Z !^/usr/(a|b)$, list, sudoedit ^/etc/x$\n"
    );
    let path = std::path::Path::new("/etc/sudoers");
    let policy = bu_sudoers::load(path, b"", &mut |_, _| Ok(text.clone().into())).unwrap();
    let person = Person {
        name: b"ub".to_vec(),
        ..Person::default()
    };
    let shown = String::from_utf8(rules(&policy, &person, b"box", b"root", false, None)).unwrap();
    assert_eq!(
        shown,
        format!(
            "User ub may run the following commands on box:\n    \
             (ALL) CWD=/tmp TIMEOUT=60 NOPASSWD: /n/id, /n/ls, TIMEOUT=120 /n/cat\n    \
             (uc) CWD=/tmp TIMEOUT=120 NOPASSWD: /n/du, \
             CWD=* PASSWD: sha224:{zeros}, sha224:{zeros} /n/df ^-h [a-z]$, \
             NOTAFTER=20990101000000Z !^/usr/(a|b)$, list, sudoedit ^/etc/x$\n"
        )
    );
    let shown = String::from_utf8(rules(&policy, &person, b"box", b"root", true, None)).unwrap();
    assert!(
        shown.ends_with(
            "Sudoers entry: /etc/sudoers\n    RunAsUsers: uc\n    Options: authenticate\n    \
             Cwd: *\n    Timeout: 120\n    NotAfter: 20990101000000Z\n    Commands:\n\t\
             !^/usr/(a|b)$\n\tlist\n\tsudoedit ^/etc/x$\n"
        ),
        "{shown}"
    );
}

#[test]
fn listings_show_each_rule() {
    let text = "Defaults env_reset, secure_path=/bin\nDefaults:ub setenv\nDefaults!C !setenv\n\
        Cmnd_Alias C = /bin/a, !/bin/b x\n\
        ua ALL=(ub, !#5 : g) NOPASSWD: /bin/a \"\", SETENV: !C, (root) PASSWD: ALL\nua ALL=(:g) /bin/c\nub ALL=ALL\n";
    let path = std::path::Path::new("/etc/sudoers");
    let policy = bu_sudoers::load(path, b"", &mut |_, _| Ok(text.into())).unwrap();
    let person = Person {
        name: b"ua".to_vec(),
        ..Person::default()
    };
    let shown =
        |verbose| String::from_utf8(rules(&policy, &person, b"box", b"root", verbose, None)).unwrap();
    assert_eq!(
        shown(false),
        "Matching Defaults entries for ua on box:\n    env_reset, secure_path=/bin\n\n\
         Runas and Command-specific defaults for ua:\n    Defaults!/bin/a, !/bin/b x !setenv\n\n\
         User ua may run the following commands on box:\n    \
         (ub, !#5 : g) NOPASSWD: /bin/a \"\", SETENV: !/bin/a, /bin/b x\n    \
         (root) SETENV: PASSWD: ALL\n    (ua : g) /bin/c\n"
    );
    assert!(shown(true).ends_with(
        "Sudoers entry: /etc/sudoers\n    RunAsUsers: root\n    \
         Options: setenv, authenticate\n    Commands:\n\tALL\n\n\
         Sudoers entry: /etc/sudoers\n    RunAsUsers: ua\n    RunAsGroups: g\n    Commands:\n\t/bin/c\n"
    ));
}

/// The breaks are the original's.
#[test]
fn a_listing_fits_the_terminal() {
    let shown = |text: &str, width, indent| String::from_utf8(fold(text.into(), Some(width), indent)).unwrap();
    let on = "User ua may run the following commands on box12345678:\n";
    assert_eq!(shown(on, 54, 8), on);
    assert_eq!(shown(on, 53, 8), on.replace(" box", "\n        box"));
    let path = format!("    path={}, tty\n", "x".repeat(40));
    assert_eq!(shown(&path, 30, 4), format!("   \n    path={},\n    tty\n", "x".repeat(40)));
    assert_eq!(shown(&path, 24, 4), path);
    // A tab in front of a command of -ll counts as one column.
    let rule = "\tsudoedit /etc/one /etc/two /etc/three\n";
    assert_eq!(shown(rule, 29, 8), rule.replace(" /etc/three", "\n        /etc/three"));
}
