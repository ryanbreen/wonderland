#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::BufRead;
use std::process::ExitCode;
pub mod replace;
const HELP: &str = "Usage: ln [OPTION]... TARGET... [DESTINATION]
Make hard links, or symbolic links with -s.
  -s --symbolic   -r --relative  Store a relative symbolic target
  -f --force  Replace existing entries   -i --interactive  Ask first
  -n --no-dereference  Treat a destination symlink as a file
  -T --no-target-directory  Require a single link name
  -t --target-directory=DIR  Put links in DIR
  -L --logical  Link the referent   -P --physical  Link the symlink
  -d -F --directory  Request a directory hard link
  -b --backup[=CONTROL]  Keep old entries   -S --suffix=TEXT  Set backup suffix
  -v --verbose  Report new links
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("symbolic", Some('s'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("interactive", Some('i'), Arg::Flag),
    Spec::new("relative", Some('r'), Arg::Flag),
    Spec::new("no-dereference", Some('n'), Arg::Flag),
    Spec::new("no-target-directory", Some('T'), Arg::Flag),
    Spec::new("target-directory", Some('t'), Arg::Required),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("logical", Some('L'), Arg::Flag),
    Spec::new("physical", Some('P'), Arg::Flag),
    Spec::new("directory", Some('d'), Arg::Flag),
    Spec::new("", Some('F'), Arg::Flag),
    Spec::new("backup", None, Arg::Optional),
    Spec::short_only("short-backup", 'b'),
    Spec::new("suffix", Some('S'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "ln";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut symbolic = false;
    let mut logical = false;
    let mut relative = false;
    let mut literal = false;
    let mut nofollow = false;
    let mut target = None;
    let mut verbose = false;
    let mut replace = false;
    let mut replacing = Replacing::default();
    let mut directory = false;
    for o in parsed.options {
        match o.name {
            "symbolic" => symbolic = true,
            "relative" => relative = true,
            "no-target-directory" => literal = true,
            "no-dereference" => nofollow = true,
            "target-directory" => {
                if target.is_some() {
                    return diag.usage("multiple target directories specified", 1);
                }
                target = o.value.map(Path::new)
            }
            "force" => {
                replace = true;
                replacing.force()
            }
            "interactive" => {
                replace = true;
                replacing.interactive()
            }
            "verbose" => verbose = true,
            "physical" => logical = false,
            "logical" => logical = true,
            "backup" | "short-backup" => replacing.backup(o.value),
            "suffix" => replacing.suffix(o.value),
            "directory" | "" => directory = true,
            _ => {}
        }
    }
    let mut files = files;
    let mut dest = None;
    if let Some(dir) = target {
        match fs::metadata(dir) {
            Ok(_) if nofollow && dir.is_symlink() => {
                return diag.error(format!("target {}: Not a directory", q(dir)), 1)
            }
            Ok(m) if m.is_dir() => {}
            Ok(_) => return diag.error(format!("target {} is not a directory", q(dir)), 1),
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                return diag.error(format!("failed to access {}: {reason}", q(dir)), 1);
            }
        }
    }
    if files.is_empty() {
        return diag.usage("missing file operand", 1);
    }
    if relative && !symbolic {
        return diag.error("cannot do --relative without --symbolic", 1);
    }
    if literal && target.is_some() {
        let text = "cannot combine --target-directory and --no-target-directory";
        return diag.error(text, 1);
    }
    if target.is_some() {
        // All the names are sources.
    } else if files.len() == 1 && !literal {
        target = Some(Path::new("."))
    } else {
        if files.len() < 2 {
            return diag.usage(
                format!(
                    "missing destination file operand after {}",
                    q(Path::new(files[0]))
                ),
                1,
            );
        }
        let last = Path::new(files.pop().unwrap());
        // A link to nothing is never made, and its name is then the operand.
        let nothing = symbolic && files.len() == 1 && files[0].is_empty();
        if !(literal || nothing || nofollow && last.is_symlink()) && last.is_dir() {
            target = Some(last)
        } else if files.len() > 1 && literal {
            return diag.usage(
                format!("extra operand {}", q(files.get(2).map_or(last, Path::new))),
                1,
            );
        } else if files.len() > 1 {
            let reason = match fs::metadata(last) {
                Ok(_) => "Not a directory".into(),
                Err(e) => bu_diag::file_error(&e),
            };
            return diag.error(format!("target {}: {reason}", q(last)), 1);
        } else {
            dest = Some(last)
        }
    }
    let backups = match replacing.backups() {
        Ok(v) => v,
        Err(e) => return diag.usage(e, 1),
    };
    let mut reports = bu_diag::Reports::default();
    // With -f, a hard link of this command does not give way to the next one, which would lose
    // it without a word. Symbolic links, a question, and numbered backups are not held to that.
    // What the disk takes for another name of the link never does, and the backup of a file that
    // was there before neither.
    let numbers = matches!(backups, Backup::Numbered);
    let keeps = replace && !symbolic && replacing.overwrite() == Overwrite::Replace;
    let mut made = Entries::default();
    let mut status = ExitCode::SUCCESS;
    for arg in files {
        let src = Path::new(arg);
        let dst = if let Some(dir) = target {
            // The last part of the name as it stands, also when it is a dot.
            let name = bu_copy::trimmed(src).as_os_str().as_encoded_bytes();
            let name = name.rsplit(|&b| b == b'/').next().unwrap_or(name);
            bu_copy::trimmed(dir).join(OsStr::from_bytes(name))
        } else {
            dest.unwrap().to_owned()
        };
        let parent = parent_dir(&dst);
        let mut source = src.to_owned();
        let mut saved = None;
        let mut same = false;
        let mut in_the_way = false;
        let mut just_made = false;
        let mut before = false;
        // Without these options, nothing gives way.
        let gives_way = replace || !matches!(backups, Backup::None);
        let mut place = None;
        let result = (|| -> io::Result<bool> {
            if relative {
                source = realpath::relative(&realpath::missing(parent)?, &realpath::missing(src)?)
            } else if !symbolic && logical {
                source = fs::canonicalize(src)?
            }
            if !symbolic && !directory {
                if source.symlink_metadata()?.is_dir() {
                    return Err(io::Error::from_raw_os_error(1));
                }
            }
            let create = |to: &Path| {
                if symbolic {
                    std::os::unix::fs::symlink(&source, to)
                } else {
                    fs::hard_link(&source, to)
                }
            };
            // Ask before anything changes, so that no error can come between a link and its record.
            if gives_way && dst.file_name().is_some() {
                place = Some(entry(&dst)?)
            }
            match create(&dst) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && gives_way => {}
                other => return other.map(|_| true),
            }
            let old = dst.symlink_metadata()?;
            before = true;
            let found = if numbers { None } else { made.holds(&dst)? };
            if found.is_some_and(|exact| keeps || !exact) {
                just_made = true;
                return Ok(false);
            }
            if old.is_dir() {
                in_the_way = true;
                return Ok(false);
            }
            if replacing.overwrite() == Overwrite::Interactive {
                bu_sys::eprint!("ln: replace {}? ", q(&dst));
                let mut line = Vec::new();
                io::stdin().lock().read_until(b'\n', &mut line)?;
                if !bu_answer::is_yes(&line) {
                    status = ExitCode::FAILURE;
                    return Ok(false);
                }
            }
            if replace::loses(src, &dst, &old, symbolic)
                && (!symbolic || matches!(backups, Backup::None))
            {
                if !symbolic && replacing.overwrite() == Overwrite::Interactive {
                    // The link that was asked for is there.
                    return Ok(true);
                }
                same = true;
                return Ok(false);
            }
            // The backup can take away a link that the path of the directory goes through.
            let real = match (&backups, dst.file_name()) {
                (Backup::None, _) | (_, None) => None,
                (_, Some(name)) => fs::canonicalize(parent).ok().map(|dir| dir.join(name)),
            };
            let at = real.as_deref().unwrap_or(&dst);
            let shown = |path: &Path| {
                let mut name = dst.as_os_str().to_owned().into_encoded_bytes();
                name.truncate(name.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1));
                name.extend(path.file_name().unwrap_or_default().as_bytes());
                PathBuf::from(OsString::from_vec(name))
            };
            // A symbolic link leads on from the folder that it is in.
            let aim = match symbolic {
                true => parent.join(&source),
                false => src.to_owned(),
            };
            // Stage in the same directory. A failed link keeps the old name.
            let change = |temp: &Path| loop {
                let Some(path) = backups.name(at)? else {
                    return fs::rename(temp, at);
                };
                let there = path.symlink_metadata();
                // The new link needs each file on its way.
                let lost = match there {
                    Ok(_) => is_on_the_way(&aim, &path),
                    Err(_) => false,
                };
                just_made = !lost && there.is_ok() && made.saves(&path)?;
                if lost || just_made || same_entry(&path, at)? {
                    return Err(io::Error::from_raw_os_error(17));
                }
                let backup = entry(&path)?;
                // The backup of a link of this command is no file of the user.
                let mut save = || match found {
                    Some(_) => made.add(&backup, true),
                    None => made.save(&backup),
                };
                if there.is_ok_and(|m| (m.dev(), m.ino()) == (old.dev(), old.ino())) {
                    // The backup is there already, as another name of the file.
                    save();
                    saved = Some(shown(&path));
                    return fs::rename(temp, at);
                }
                let taken = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
                let kept = match backups.set_aside(at, &path) {
                    // Another program has taken the name. A numbered backup gets the next one.
                    Err(e) if taken(&e) => continue,
                    // Another program has moved the file away.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                    done => {
                        done?;
                        save();
                        true
                    }
                };
                // What another program puts at the destination meanwhile stays, and so does
                // the backup then. With numbers, it gets one too.
                match bu_copy::rename_new(temp, at) {
                    Err(e) if taken(&e) && (!kept || matches!(backups, Backup::Numbered)) => {
                        continue
                    }
                    Err(e) if !kept => return Err(e),
                    Err(e) => {
                        return match bu_copy::rename_new(&path, at) {
                            Err(back) if !taken(&back) => Err(back),
                            _ => Err(e),
                        }
                    }
                    Ok(()) => {
                        saved = kept.then(|| shown(&path));
                        return Ok(());
                    }
                }
            };
            replace::staged(at, create, change).map(|()| true)
        })();
        if same {
            status = diag.error(format!("{} and {} are the same file", q(src), q(&dst)), 1)
        }
        if just_made {
            let (to, from) = (q(&dst), q(src));
            let text = format!("will not overwrite just-created {to} with {from}");
            status = diag.error(text, 1)
        }
        if in_the_way {
            let name = bu_diag::input_name(dst.as_os_str());
            status = diag.error(format!("{name}: cannot overwrite directory"), 1)
        }
        if let Some(place) = place.filter(|_| result.as_ref().is_ok_and(|done| *done)) {
            made.add(&place, before)
        }
        match result {
            Ok(true) if verbose => {
                // -L leads to another path, and the name is still the one that was given.
                let (arrow, from) = match symbolic {
                    true => ("->", source.as_path()),
                    false => ("=>", src),
                };
                let prefix = saved.map(|p| format!("{} ~ ", q(&p))).unwrap_or_default();
                reports.line(format_args!("{prefix}{} {arrow} {}", q(&dst), q(from)))
            }
            Err(e) if !just_made => {
                let is_gone = match logical {
                    true => source.metadata().is_err(),
                    false => source.symlink_metadata().is_err(),
                };
                if !symbolic && e.kind() != io::ErrorKind::PermissionDenied && is_gone {
                    status = diag.error(
                        format!("failed to access {}: {}", q(src), bu_diag::file_error(&e)),
                        1,
                    );
                    continue;
                }
                if !symbolic && !directory && source.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                    let label = String::from_utf8(
                        bu_quote::Style::ShellEscape
                            .quote_bytes(src.as_os_str().as_encoded_bytes()),
                    )
                    .expect("shell escape quotes malformed bytes");
                    status = diag.error(format!("{label}: hard link not allowed for directory"), 1);
                    continue;
                }
                let kind = if symbolic { "symbolic" } else { "hard" };
                // Name the file that the reason is about.
                let what = match e.kind() {
                    io::ErrorKind::TooManyLinks if !symbolic => format!("to {}", q(src)),
                    io::ErrorKind::AlreadyExists
                    | io::ErrorKind::QuotaExceeded
                    | io::ErrorKind::ReadOnlyFilesystem
                    | io::ErrorKind::StorageFull => q(&dst).into(),
                    io::ErrorKind::InvalidFilename if symbolic => format!("{} -> {}", q(&dst), q(&source)),
                    _ if symbolic && source.as_os_str().is_empty() => format!("{} -> ''", q(&dst)),
                    _ if symbolic => q(&dst).into(),
                    _ => format!("{} => {}", q(&dst), q(src)),
                };
                let reason = bu_diag::file_error(&e);
                status = diag.error(format!("failed to create {kind} link {what}: {reason}"), 1)
            }
            _ => {}
        }
    }
    reports.finish(&diag, status)
}
use bu_copy::{entry, is_on_the_way, same_entry, Backup, Entries, Overwrite, Replacing};
use replace::parent_dir;
use std::{
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Path, PathBuf},
};
fn q(p: &Path) -> bu_quote::Quoted {
    bu_quote::diagnostic(p)
}
