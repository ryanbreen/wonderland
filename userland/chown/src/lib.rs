#![forbid(unsafe_code)]
mod mode;
use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Spec};
use bu_sys::{
    accounts::{self, Table},
    identity::parse::id,
    Found, Look,
};
use bu_walk::{
    tree::{self, Event, Next},
    Follow,
};
pub use bu_walk::far::before_dots;
pub use mode::{mode, unmade, Fresh, Made};
use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
};
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::MetadataExt,
    path::Path,
    process::ExitCode,
};

const OPTIONS: &[Spec] = &[
    Spec::new("from", None, Arg::Required),
    Spec::new("reference", None, Arg::Required),
    Spec::new("recursive", Some('R'), Arg::Flag),
    Spec::new("changes", Some('c'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("silent", Some('f'), Arg::Flag),
    Spec::new("quiet", None, Arg::Flag),
    Spec::new("preserve-root", None, Arg::Flag),
    Spec::new("no-preserve-root", None, Arg::Flag),
    Spec::new("no-dereference", Some('h'), Arg::Flag),
    Spec::new("dereference", None, Arg::Flag),
    Spec::short_only("H", 'H'),
    Spec::short_only("L", 'L'),
    Spec::short_only("P", 'P'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

/// A user by name, or by number when no user has that name (chown(1p)), and the
/// group of the account. A name of digits is none if a directory has it and does not tell its ID.
/// The error is what a message has after the name: nothing, or that reason.
pub fn user(name: impl AsRef<OsStr>) -> Result<(u32, Option<u32>), String> {
    let name = name.as_ref().as_bytes();
    let id = number(name);
    match accounts::named_user(name).map_err(reason)?.or_else(|| accounts::user_by_id(id?)) {
        Some(user) => Ok((user.uid, Some(user.gid))),
        None => Ok((id.ok_or_else(String::new)?, None)),
    }
}
/// A group, in the same way.
pub fn group(name: impl AsRef<OsStr>) -> Result<u32, String> {
    let name = name.as_ref().as_bytes();
    Table::Groups.named_id(name).map_err(reason)?.or_else(|| number(name)).ok_or_else(String::new)
}
fn reason(why: io::Error) -> String {
    format!(": {why}")
}
/// An ID, which may have blanks and a plus sign before it.
fn number(name: &[u8]) -> Option<u32> {
    let name = name.trim_ascii_start();
    id(name.strip_prefix(b"+").unwrap_or(name))
}

#[derive(Default, Clone, Copy)]
struct Owner {
    uid: Option<u32>,
    gid: Option<u32>,
}
/// The names of an owner and a group, where they were not given as numbers.
#[derive(Default)]
struct Names(Option<OsString>, Option<OsString>);
impl Names {
    /// What a report calls the new owner, and whether it speaks of the group alone. As in
    /// the reference, a number for the owner is left out before the name of a group.
    fn label(self, to: Owner, group_only: bool) -> (OsString, bool) {
        let number = |id: Option<u32>| id.map(|id| id.to_string().into());
        let Self(user, group) = self;
        let numbered = to.uid.is_none() && group.is_none();
        if (group_only || numbered) && to.gid.is_some() {
            return (group.or(number(to.gid)).unwrap_or_default(), true);
        }
        let user = user.or(number(to.uid).filter(|_| group.is_none()));
        let mut label = user.unwrap_or_default();
        if let Some(group) = group.or(number(to.gid)) {
            label.push(":");
            label.push(group);
        }
        (label, false)
    }
}
impl Owner {
    /// A warning names the command `name`.
    fn parse(spec: &OsStr, group_only: bool, name: &str) -> Result<(Self, Names), String> {
        let bytes = spec.as_bytes();
        if group_only {
            return Self::fields(spec, b"", Some(bytes));
        }
        let at = |mark| {
            let end = bytes.iter().position(|&b| b == mark)?;
            Some((&bytes[..end], Some(&bytes[end + 1..])))
        };
        let (user, group) = at(b':').unwrap_or((bytes, None));
        let read = Self::fields(spec, user, group);
        // The old separator counts where the whole is no user.
        let old = at(b'.').filter(|_| read.is_err() && group.is_none());
        match old.map(|(user, group)| Self::fields(spec, user, group)) {
            Some(Ok(owner)) => {
                let spec = bu_quote::locale(spec);
                Diagnostics(name).error(format!("warning: '.' should be ':': {spec}"), 0);
                Ok(owner)
            }
            _ => read,
        }
    }
    /// An empty group stands for the one of the user's account.
    fn fields(spec: &OsStr, u: &[u8], g: Option<&[u8]>) -> Result<(Self, Names), String> {
        let invalid = |what: &str| format!("invalid {what}: {}", bu_quote::locale(spec));
        let mut out = Self::default();
        let mut names = Names::default();
        if !u.is_empty() {
            let trailing = g == Some(&b""[..]);
            let (uid, primary) = user(OsStr::from_bytes(u))
                .map_err(|why| invalid(if trailing { "spec" } else { "user" }) + &why)?;
            out.uid = Some(uid);
            names.0 = accounts::user(u).map(|_| OsStr::from_bytes(u).to_owned());
            if trailing {
                if number(u).is_some() {
                    return Err(invalid("spec"));
                }
                let gid = primary.ok_or_else(|| invalid("spec"))?;
                out.gid = Some(gid);
                names.1 = bu_sys::group_name(gid);
            }
        }
        if let Some(g) = g.filter(|g| !g.is_empty()) {
            out.gid = Some(group(OsStr::from_bytes(g)).map_err(|why| invalid("group") + &why)?);
            let named = Table::Groups.id_of(g).is_some();
            names.1 = named.then(|| OsStr::from_bytes(g).to_owned());
        }
        Ok((out, names))
    }
    fn matches(self, m: &Look) -> bool {
        self.uid.is_none_or(|n| n == m.uid) && self.gid.is_none_or(|n| n == m.gid)
    }
    fn describe(self, group_only: bool) -> OsString {
        let mut label = OsString::new();
        if let Some(uid) = self.uid {
            label.push(bu_sys::owner_name(uid).unwrap_or_else(|| uid.to_string().into()))
        }
        if let Some(gid) = self.gid {
            if !group_only {
                label.push(":")
            }
            label.push(bu_sys::group_name(gid).unwrap_or_else(|| gid.to_string().into()))
        }
        label
    }
}

enum Change<'a> {
    Mode(&'a str, u32),
    Reference(u32),
    /// The new owner, the one that a file must have, whether to speak of the group alone,
    /// and what to call the new owner.
    Owner(Owner, Owner, bool, OsString),
}
/// The report on a file that nothing is known about.
fn left_alone(q: &str, to: &Owner, group_only: bool, new: &OsStr) -> OsString {
    let what = if group_only { "group" } else { "ownership" };
    let mut line = OsString::from(format!("failed to change {what} of {q}"));
    if to.uid.or(to.gid).is_some() {
        line.push(" to ");
        line.push(new);
    }
    line.push("\n");
    line
}

impl Change<'_> {
    /// Change the owner of a file in a tree, without a look at it first. False leaves it to
    /// `apply`, which finds out what is wrong. Only Linux takes the set-ID bits away by itself.
    fn at_once(&self, at: tree::At) -> bool {
        #[cfg(target_os = "linux")]
        if let (Self::Owner(to, from, ..), Some(entry)) = (self, at.entry()) {
            let any = from.uid.or(from.gid).is_none();
            let keep = |id: Option<u32>| id.unwrap_or(u32::MAX);
            let change = || entry.set_owner_nofollow(keep(to.uid), keep(to.gid));
            return any && entry.parent.is_some() && change().is_ok();
        }
        let _ = at;
        false
    }

    /// The report with -v on a directory in a tree that could not be read.
    fn unread(&self, path: &Path, out: &mut impl Write) -> io::Result<()> {
        let q = bu_quote::diagnostic(path);
        match self {
            Self::Owner(to, _, group_only, new) => {
                out.write_all(left_alone(&q, to, *group_only, new).as_bytes())
            }
            _ => writeln!(out, "{q} could not be accessed"),
        }
    }

    /// `path` is the file's name in messages, and `deref` whether a link was followed. INSIDE
    /// is for what is found in a tree. The result is whether there was anything to look at.
    fn apply(
        &self,
        path: &Path,
        found: io::Result<Found>,
        deref: bool,
        inside: bool,
        verbose: bool,
        changes: bool,
        out: &mut impl Write,
        complain: &mut dyn FnMut(String),
    ) -> Result<bool, String> {
        // Most files change without a word.
        let quoted = || bu_quote::diagnostic(path);
        // An error stands between the reports before it and the one on its file.
        let mut complain = |out: &mut dyn Write, message| {
            let _ = out.flush();
            complain(message);
        };
        let (found, m) = match found.and_then(|found| Ok((found.look()?, found))) {
            Ok((m, found)) => (found, m),
            Err(e) => {
                let q = quoted();
                let dangling = deref && path.is_symlink();
                let reason = file_error(&e);
                let Self::Owner(to, _, group_only, new) = self else {
                    complain(
                        out,
                        match dangling {
                            true if inside => format!("cannot dereference {q}: {reason}"),
                            true if e.kind() == io::ErrorKind::NotFound => {
                                format!("cannot operate on dangling symlink {q}")
                            }
                            _ => format!("cannot access {q}: {reason}"),
                        },
                    );
                    if verbose {
                        writeln!(out, "{q} could not be accessed").map_err(|e| file_error(&e))?;
                    }
                    return Ok(false);
                };
                let verb = if dangling { "dereference" } else { "access" };
                complain(out, format!("cannot {verb} {q}: {reason}"));
                if verbose {
                    let line = left_alone(&q, to, *group_only, new);
                    out.write_all(line.as_bytes()).map_err(|e| file_error(&e))?;
                }
                return Ok(true);
            }
        };
        if let Self::Owner(to, from, group_only, new) = self {
            let what = if *group_only { "group" } else { "ownership" };
            let old = Owner {
                uid: (!group_only).then_some(m.uid),
                gid: to.gid.map(|_| m.gid),
            };
            if !from.matches(&m) {
                if verbose {
                    let q = quoted();
                    let mut line = OsString::from(format!("{what} of {q} retained"));
                    if to.uid.or(to.gid).is_some() {
                        line.push(" as ");
                        line.push(old.describe(*group_only));
                    }
                    line.push("\n");
                    out.write_all(line.as_bytes()).map_err(|e| file_error(&e))?;
                }
                return Ok(true);
            }
            // A call without a new owner or group still has the system clear the
            // set-user-ID and set-group-ID bits of a program, as any call does.
            let result = found.chown(to.uid, to.gid);
            if let Err(e) = &result {
                // The reason names the group where no owner was asked for.
                let what = if to.uid.is_none() { "group" } else { what };
                let q = quoted();
                complain(out, format!("changing {what} of {q}: {}", file_error(e)));
            }
            let same = to.matches(&m);
            if to.uid.is_none() && to.gid.is_none() {
                if verbose {
                    let q = quoted();
                    let line = match &result {
                        Ok(()) => format!("ownership of {q} retained"),
                        Err(_) => format!("failed to change ownership of {q}"),
                    };
                    writeln!(out, "{line}").map_err(|e| file_error(&e))?;
                }
            } else if verbose || changes && !same && result.is_ok() {
                let (q, old) = (quoted(), old.describe(*group_only));
                let same = same && result.is_ok();
                let mut line = if same {
                    OsString::from(format!("{what} of {q} retained as "))
                } else {
                    let verb = if result.is_err() {
                        "failed to change"
                    } else {
                        "changed"
                    };
                    OsString::from(format!("{verb} {what} of {q} from "))
                };
                line.push(old);
                if !same {
                    line.push(" to ");
                    line.push(new)
                }
                line.push("\n");
                out.write_all(line.as_bytes()).map_err(|e| file_error(&e))?;
            }
        } else {
            if m.is_symlink() {
                if verbose {
                    let q = quoted();
                    writeln!(
                        out,
                        "neither symbolic link {q} nor referent has been changed"
                    )
                    .map_err(|e| file_error(&e))?
                }
                return Ok(true);
            }
            let old = m.mode & 0o7777;
            let new = match self {
                Self::Mode(text, mask) => mode(text, old, m.is_dir(), *mask).unwrap(),
                Self::Reference(bits) => *bits,
                _ => unreachable!(),
            };
            let changed = found.set_mode(new);
            if let Err(e) = &changed {
                let (q, reason) = (quoted(), file_error(e));
                complain(out, format!("changing permissions of {q}: {reason}"));
            }
            if verbose || changes && old != new && changed.is_ok() {
                let show = |n| format!("{n:04o} ({})", &bu_sys::mode_string(n)[1..]);
                let (q, from, to) = (quoted(), show(old), show(new));
                let line = if changed.is_err() {
                    format!("failed to change mode of {q} from {from} to {to}")
                } else if old == new {
                    format!("mode of {q} retained as {from}")
                } else {
                    format!("mode of {q} changed from {from} to {to}")
                };
                writeln!(out, "{line}").map_err(|e| file_error(&e))?;
            }
            if let (Self::Mode(text, mask), Ok(())) = (self, changed) {
                if text.starts_with('-') && *mask != 0 {
                    let expected = mode(text, old, m.is_dir(), 0).unwrap();
                    if new & !expected != 0 {
                        return Err(format!(
                            "{}: new permissions are {}, not {}",
                            quoted(),
                            &bu_sys::mode_string(new)[1..],
                            &bu_sys::mode_string(expected)[1..]
                        ));
                    }
                }
            }
        }
        Ok(true)
    }
}

/// Whether links lead to each other without an end.
fn is_loop(error: &io::Error) -> bool {
    error.raw_os_error() == Some(bu_sys::errno::ELOOP)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("chown", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    let d = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return d.error(e, 1);
    }
    let chmod = name == "chmod";
    let grp = name == "chgrp";
    let mut minus_modes = Vec::new();
    let mut args: Vec<_> = argv.skip(1).collect();
    // Minus can start a symbolic or numeric mode, even after a flag.
    if chmod {
        let mut scanning = true;
        let mut reference = false;
        args.retain(|word| {
            if !scanning || std::mem::take(&mut reference) {
                return true;
            }
            if word == "--" {
                scanning = false;
                return true;
            }
            reference = word == "--reference";
            if let Some(s) = word
                .to_str()
                .filter(|s| s.starts_with('-') && *s != "-" && !s.starts_with("--"))
                .filter(|s| mode(s, 0, false, 0).is_some())
            {
                minus_modes.push(s.to_owned());
                return false;
            }
            true
        });
    }
    let minus_mode = minus_modes.join(",");
    let parsed = match bu_opt::getopt_native(if !chmod { OPTIONS } else { &OPTIONS[1..] }, &args) {
        Ok(p) => p,
        Err(e) => return d.usage_os(&e, 1),
    };
    let (mut recursive, mut verbose, mut changes, mut quiet) = (false, false, false, false);
    let mut walk = bu_walk::Options {
        follow: if chmod {
            Follow::Arguments
        } else {
            Follow::Physical
        },
        unsorted: true,
        direct: chmod,
        ..Default::default()
    };
    let mut reference = None;
    let mut from = Owner::default();
    let mut deref = None;
    for o in parsed.options {
        match o.name {
            "help" => {
                let spec = match name {
                    "chmod" => "MODE",
                    "chgrp" => "GROUP",
                    _ => "OWNER[:GROUP]",
                };
                let extra = if !chmod {
                    "  --from=OWNER[:GROUP]  Only change matching files\n"
                } else {
                    ""
                };
                return d.help(&format!("Usage: {name} [OPTION]... {spec} FILE...\n  --reference=FILE  Use this file instead of {spec}\n  -R, --recursive  Visit directory contents\n  -H -L -P  Follow argument links, all links or no links when walking\n  -h, --no-dereference  Leave link targets alone\n  --dereference  Act on link targets\n  --[no-]preserve-root  Protect or allow recursive changes to /\n  -v, --verbose  Report each change or retention\n  -c, --changes  Report changes only\n  -f, --quiet, --silent  Suppress file errors\n{extra}  --help  Show usage\n  --version  Show release\n"),0);
            }
            "version" => return d.version(version, 0),
            "recursive" => recursive = true,
            "verbose" => {
                verbose = true;
                changes = false
            }
            "changes" => {
                changes = true;
                verbose = false
            }
            "silent" | "quiet" => quiet = true,
            "reference" => reference = o.value,
            "from" => {
                // The value is OWNER:GROUP for chgrp too. A later option changes the
                // fields that it names.
                match Owner::parse(o.value.unwrap(), false, name) {
                    Ok((now, _)) => {
                        from.uid = now.uid.or(from.uid);
                        from.gid = now.gid.or(from.gid);
                    }
                    Err(e) => return d.error(e, 1),
                }
            }
            "H" => walk.follow = Follow::Arguments,
            "L" => walk.follow = Follow::Logical,
            "P" => walk.follow = Follow::Physical,
            "preserve-root" | "no-preserve-root" => walk.preserve_root = o.name == "preserve-root",
            "dereference" | "no-dereference" => deref = Some(o.name == "dereference"),
            _ => unreachable!(),
        }
    }
    if recursive && walk.follow == Follow::Physical && deref == Some(true) {
        return d.error("-R --dereference requires either -H or -L", 1);
    }
    if reference.is_some() && !minus_modes.is_empty() {
        return d.usage("cannot combine mode and --reference options", 1);
    }
    let mut files = parsed.operands.as_slice();
    let named = reference.is_some() || !minus_mode.is_empty();
    match files {
        [] => return d.usage("missing operand", 1),
        [only] if !named => {
            let only = bu_quote::locale(only);
            return d.usage(format!("missing operand after {only}"), 1);
        }
        _ => (),
    }
    let change = if let Some(path) = reference {
        let m = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) => {
                return d.error(
                    format!(
                        "failed to get attributes of {}: {}",
                        bu_quote::diagnostic(path),
                        file_error(&e)
                    ),
                    1,
                )
            }
        };
        if chmod {
            Change::Reference(m.mode() & 0o7777)
        } else {
            let to = Owner {
                uid: (!grp).then(|| m.uid()),
                gid: Some(m.gid()),
            };
            let names = Names(
                to.uid.and_then(bu_sys::owner_name),
                bu_sys::group_name(m.gid()),
            );
            let (new, grp) = names.label(to, grp);
            Change::Owner(to, from, grp, new)
        }
    } else {
        let spec = if minus_mode.is_empty() {
            let spec = files[0];
            files = &files[1..];
            spec
        } else {
            OsStr::new(&minus_mode)
        };
        if chmod {
            let Some(s) = spec.to_str() else {
                return d.usage(format!("invalid mode: {}", bu_quote::locale(spec)), 1);
            };
            let mask = bu_sys::replace_umask(0);
            if mode(s, 0, false, mask).is_none() {
                return d.usage(format!("invalid mode: {}", bu_quote::locale(s)), 1);
            }
            Change::Mode(s, mask)
        } else {
            match Owner::parse(spec, grp, name) {
                Ok((to, names)) => {
                    let (new, grp) = names.label(to, grp);
                    Change::Owner(to, from, grp, new)
                }
                Err(e) => return d.error(e, 1),
            }
        }
    };
    let mut status = 0;
    let result = bu_diag::stdout(|out| {
        for file in files {
            let root = Path::new(file);
            let mut visit = |path: &Path, at: tree::At, event: Event| {
                let follow = deref.unwrap_or(
                    !recursive
                        || walk.follow == Follow::Logical
                        || walk.follow == Follow::Arguments && (!chmod || root == path),
                );
                let mut complain = |message| {
                    status = 1;
                    if !quiet {
                        d.error(message, 1);
                    }
                };
                let r = match event {
                    // chmod may grant the access needed to read the children.
                    // Ownership changes still finish directories last.
                    Event::Enter if !chmod => return Next::On,
                    Event::Leave if chmod => return Next::On,
                    Event::Protected => {
                        status = 1;
                        let same = match path.as_os_str() == "/" {
                            true => "",
                            false => " (same as '/')",
                        };
                        let shown = bu_quote::diagnostic(path);
                        let text = "it is dangerous to operate recursively on";
                        d.error(format_args!("{text} {shown}{same}"), 1);
                        d.error("use --no-preserve-root to override this failsafe", 1);
                        return Next::On;
                    }
                    Event::Unread(e) => {
                        let _ = out.flush();
                        complain(format!(
                            "cannot read directory {}: {}",
                            bu_quote::diagnostic(path),
                            file_error(&e)
                        ));
                        let told = verbose.then(|| change.unread(path, out));
                        told.unwrap_or(Ok(())).map(|()| true).map_err(|e| file_error(&e))
                    }
                    Event::Leaf(_) if !(follow || verbose || changes) && change.at_once(at) => {
                        return Next::On;
                    }
                    // A link back to a folder on the way is changed, and not entered again.
                    _ => {
                        let enters = matches!(event, Event::Enter);
                        // chmod looks at what a link named to it leads to, also to leave it alone.
                        let found = match at.find(follow) {
                            Ok(link)
                                if chmod
                                    && !follow
                                    && walk.follow != Follow::Physical
                                    && root == path
                                    && path.is_symlink() =>
                            {
                                fs::metadata(path).err().filter(is_loop).map_or(Ok(link), Err)
                            }
                            found => found,
                        };
                        let inside = deref == Some(true) && root != path;
                        let (verbose, complain) = (verbose, &mut complain);
                        let seen = change
                            .apply(path, found, follow, inside, verbose, changes, out, complain);
                        // A directory that cannot be reached is not entered.
                        if enters && matches!(seen, Ok(false)) {
                            return Next::Skip;
                        }
                        seen
                    }
                };
                if let Err(e) = r {
                    let _ = out.flush();
                    complain(e);
                }
                Next::On
            };
            if recursive {
                tree::walk(root, walk, deref == Some(false), visit)
            } else {
                visit(root, tree::At::whole(root), Event::Leaf(0));
            }
        }
        Ok(())
    });
    d.finish(result, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the reference calls each new owner, recorded as root.
    #[test]
    fn a_report_names_the_owner_as_the_reference_does() {
        for (spec, label, group) in [
            ("+3:+4", "3:4", false),
            ("root:+70000", "root:70000", false),
            ("+70000", "70000", false),
            ("+70000:daemon", ":daemon", false),
            (":daemon", ":daemon", false),
            (":+70000", "70000", true),
            (".+70000", "70000", true),
            ("root.daemon", "root:daemon", false),
            (" 5", "5", false),
        ] {
            let (to, names) = Owner::parse(OsStr::new(spec), false, "chown").unwrap();
            let (shown, alone) = names.label(to, false);
            assert_eq!((shown.to_str(), alone), (Some(label), group), "{spec}");
        }
        for spec in ["+6.", "nosuch.+6", "+6.nosuch", "+6.6.6"] {
            let error = Owner::parse(OsStr::new(spec), false, "chown").err();
            assert_eq!(
                error,
                Some(format!("invalid user: {}", bu_quote::locale(spec)))
            );
        }
    }
}
