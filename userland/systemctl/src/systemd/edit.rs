//! `edit`: a drop-in or a unit file in the user's editor, or from the standard input.
use super::{fail, manager::Manager, other, Did, Options};
use crate::safe;
use bu_unit::{How, Name, Problem, Units};
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
};

/// The lines around what a drop-in will have.
const ABOVE: &str =
    "### What stands between this line and the next one with ### goes into the file.";
const BELOW: &str = "### From here on, nothing is kept.";
/// The most that one file takes from the standard input.
const MOST: u64 = 16 << 20;

/// One file to be written.
struct Work {
    path: PathBuf,
    /// The files that it stands beside, or that it takes the place of.
    sources: Vec<PathBuf>,
    /// It is a unit file, and not a drop-in.
    whole: bool,
    draft: Option<Draft>,
}

/// What the editor shows.
struct Draft {
    path: PathBuf,
    /// The line that stands above what is for the file, and the text that the program put after it.
    /// A whole file has neither.
    around: Option<(String, Vec<u8>)>,
}

impl Work {
    fn new(path: PathBuf, sources: Vec<PathBuf>, whole: bool) -> Self {
        Self {
            path,
            sources,
            whole,
            draft: None,
        }
    }
}

/// The name under which a whole file is edited: that of its file, for a unit can have more names.
/// What is changed for an instance does not change the template of the others.
fn file_name(unit: &Name, source: Option<&PathBuf>) -> Name {
    let file = source.and_then(|path| path.file_name()?.to_str());
    let Some(file) = file.and_then(Name::new) else {
        return unit.clone();
    };
    match unit.instance() {
        Some(instance) if file.is_template() => file.with(instance).unwrap_or(file),
        _ => file,
    }
}

pub fn edit(o: &Options, words: &[&str]) -> Did<u8> {
    let person = io::stdin().is_terminal() && io::stdout().is_terminal();
    if !o.stdin && !person {
        return fail("Cannot edit units interactively if not on a tty.");
    }
    if o.global() && o.runtime {
        return fail("--runtime cannot be used with --global.");
    }
    if o.full && o.drop_in.is_some() {
        return fail("--full and --drop-in= cannot be used together.");
    }
    let drop_in = match o.drop_in.as_deref() {
        None => "override.conf".to_owned(),
        Some(name) if name.is_empty() || name.contains('/') || name.starts_with('.') => {
            return fail(format!("Invalid drop-in file name '{}'.", safe(name)))
        }
        Some(name) if name.ends_with(".conf") => name.into(),
        Some(name) => format!("{name}.conf"),
    };
    let units = match Units::new(None, o.place.scope) {
        Ok(units) => units,
        Err(e) => {
            return fail(format!(
                "Failed to look for unit files: {}",
                safe(&e.to_string())
            ))
        }
    };
    let how = How {
        runtime: o.runtime,
        force: false,
    };
    let folder = units.at(how).to_owned();
    let mut works = Vec::new();
    for name in named(o, words)? {
        let Some(unit) = Name::new(&name) else {
            return fail(format!("Failed to edit {}: Invalid argument", safe(&name)));
        };
        let sources = match units.files(&unit) {
            Ok(sources) => sources,
            Err(Problem::Missing(_)) if o.force > 0 => Vec::new(),
            Err(Problem::Missing(_)) if o.breenix() && super::init::table(&name) => {
                return fail(format!(
                    "Cannot edit {}: it is in init's table. Edit /etc/breenix/services, and then use 'systemctl daemon-reload': services(5).",
                    safe(&name)
                ));
            }
            Err(Problem::Missing(_)) => {
                let user = if o.user() { " --user" } else { "" };
                bu_sys::eprintln!("No files found for {}.", safe(&name));
                return fail(format!(
                    "Run 'systemctl{user} edit --force --full {}' to create a new unit.",
                    safe(&name)
                ));
            }
            Err(e @ Problem::Masked(_)) => {
                return fail(format!(
                    "Cannot edit {}: {}.",
                    safe(&name),
                    safe(&e.to_string())
                ))
            }
            Err(e) => {
                return fail(format!(
                    "Failed to edit {}: {}",
                    safe(&name),
                    safe(&e.to_string())
                ))
            }
        };
        // A runtime file under one in /etc would change nothing.
        let hidden =
            o.runtime && o.full && sources.first().is_some_and(|path| path.starts_with("/etc"));
        if hidden {
            return fail(format!(
                "Failed to edit {} for this run of the system alone: '{}' would override it.",
                safe(&name),
                safe(&sources[0].to_string_lossy())
            ));
        }
        let work = if o.full {
            let sources: Vec<_> = sources.into_iter().take(1).collect();
            let file = file_name(&unit, sources.first());
            Work::new(folder.join(file.as_str()), sources, true)
        } else {
            let path = folder.join(format!("{unit}.d")).join(&drop_in);
            Work::new(path, sources, false)
        };
        // As `link` makes one to a file that somebody has elsewhere.
        if let Ok(to) = fs::read_link(&work.path) {
            if o.force == 0 {
                return fail(format!(
                    "Failed to edit {}: '{}' is a link to '{}'. With --force a file takes its place.",
                    safe(&name),
                    safe(&work.path.to_string_lossy()),
                    safe(&to.to_string_lossy())
                ));
            }
        }
        works.push(work);
    }
    let status = if o.stdin {
        from_input(&works)?
    } else {
        by_hand(&mut works)?
    };
    if o.global() || o.no_reload || super::offline() || (!o.user() && !super::booted()) {
        return Ok(status);
    }
    let mut manager = Manager::open(o)?;
    manager.ask(o);
    other::reread(&mut manager, "Reload")?;
    Ok(status)
}

/// The names that the words mean. Only patterns need a service manager for this.
fn named(o: &Options, words: &[&str]) -> Did<Vec<String>> {
    if words.iter().any(|word| super::is_glob(word)) {
        return Manager::open(o)?.names(o, words, "service");
    }
    let mut names: Vec<String> = Vec::new();
    for word in words {
        let name = super::meant(o, word, "service");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(names)
}

fn from_input(works: &[Work]) -> Did<u8> {
    let mut text = Vec::new();
    if let Err(e) = io::stdin().take(MOST + 1).read_to_end(&mut text) {
        return fail(format!(
            "Failed to read the standard input: {}",
            bu_sys::errno::reason(&e)
        ));
    }
    if text.len() as u64 > MOST {
        return fail("The standard input is too large for a unit file.");
    }
    if text.trim_ascii().is_empty() {
        bu_sys::eprintln!("Stripped stdin content is empty, not writing file.");
        return Ok(0);
    }
    let mut status = 0;
    for work in works {
        if write(work, &text).is_err() {
            status = 1;
        }
    }
    Ok(status)
}

/// Gives a new file the owner, the group, and the rights of the one that it takes the place of. One
/// that is new, or that takes the place of a link, belongs to whoever runs this: the file behind the
/// link can be somebody else's, who would then change the unit. It can be read by everybody, unless
/// a file that it is made from cannot.
fn set_rights(file: &fs::File, work: &Work) -> io::Result<()> {
    let like = |path: &PathBuf| fs::metadata(path).ok();
    let old = fs::symlink_metadata(&work.path).ok();
    let mode = match old.filter(|old| old.is_file()) {
        Some(old) => {
            let mode = old.mode() & 0o777;
            let own = file.metadata()?;
            // A user can give a file to a group of his, and only root can give it away.
            let _ = fchown(file, Some(old.uid()), Some(old.gid()))
                .or_else(|_| fchown(file, None, Some(old.gid())));
            if own.gid() == old.gid() || file.metadata()?.gid() == old.gid() {
                mode
            } else {
                // The group is another one, and those of the old one are among all others now.
                mode & 0o700 | mode & (mode >> 3) & 0o007
            }
        }
        None => {
            let narrow = |mode, path| like(path).map_or(mode, |data| mode & data.mode());
            work.sources.iter().fold(0o644, narrow)
        }
    };
    file.set_permissions(fs::Permissions::from_mode(mode))
}

/// Has the file with this name, or none, and never half of it.
fn write(work: &Work, text: &[u8]) -> Did<()> {
    let path = &work.path;
    let mut text = text.trim_ascii().to_vec();
    text.push(b'\n');
    let result = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| {
            let (mut file, beside) = beside(path)?;
            let done = file.write_all(&text);
            let done = done.and_then(|()| set_rights(&file, work));
            let done = done.and_then(|()| file.sync_all());
            let done = done.and_then(|()| fs::rename(&beside, path));
            if done.is_err() {
                let _ = fs::remove_file(&beside);
            }
            done
        });
    let name = safe(&path.to_string_lossy());
    match result {
        Ok(()) => bu_sys::eprintln!("Successfully installed edited file '{name}'."),
        Err(e) => {
            return fail(format!(
                "Failed to write '{name}': {}",
                bu_sys::errno::reason(&e)
            ))
        }
    }
    Ok(())
}

/// A new file in the same folder. Until it is done, nobody else reads it: it can have the text of a
/// file that is not for everybody.
fn beside(path: &Path) -> io::Result<(fs::File, PathBuf)> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for n in 0..100 {
        let own = format!(".#{name}.{}.{n}", std::process::id());
        let at = path.with_file_name(own);
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&at);
        match file {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(file) => return Ok((file, at)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// What the editor shows first, the line with which it begins, and what stands around the text.
type Shown = (Vec<u8>, usize, Option<(String, Vec<u8>)>);

fn draft(work: &Work) -> io::Result<Shown> {
    let old = match fs::read(&work.path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        other => other?,
    };
    if work.whole {
        let text = match work.sources.first() {
            Some(path) if old.is_empty() => fs::read(path)?,
            _ => old,
        };
        return Ok((text, 1, None));
    }
    let above = unlike(ABOVE, &old);
    let mut text = format!("### {}\n{above}\n\n", work.path.display()).into_bytes();
    let mut below = format!("{}\n", unlike(BELOW, &old)).into_bytes();
    text.extend(old);
    text.extend(b"\n\n");
    for path in work.sources.iter().filter(|path| **path != work.path) {
        below.extend(format!("\n### {}\n", path.display()).bytes());
        for line in fs::read(path)?.split_inclusive(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            below.extend(if line.is_empty() { &b"#"[..] } else { b"# " });
            below.extend(line);
            below.push(b'\n');
        }
    }
    text.extend(&below);
    Ok((text, 4, Some((above, below))))
}

/// A line that the text does not have yet.
fn unlike(line: &str, text: &[u8]) -> String {
    let mut own = line.to_owned();
    let mut n = 1;
    while find(text, own.as_bytes()).next().is_some() {
        n += 1;
        own = format!("{line} ({n})");
    }
    own
}

/// The places of a whole line in a text, and where the next one begins.
fn find<'a>(text: &'a [u8], line: &'a [u8]) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut at = 0;
    let lines = text.split_inclusive(|&b| b == b'\n').map(move |own| {
        let start = at;
        at += own.len();
        (start, own)
    });
    let same = move |(at, own): (usize, &[u8])| {
        (own.trim_ascii_end() == line).then_some((at, at + own.len()))
    };
    lines.filter_map(same)
}

/// What of the edited text is for the file. A line like one of the program's own ends nothing if
/// somebody else wrote it.
fn kept<'a>(around: &Option<(String, Vec<u8>)>, text: &'a [u8]) -> &'a [u8] {
    let Some((above, below)) = around else {
        return text.trim_ascii();
    };
    let from = find(text, above.as_bytes()).next();
    let text = &text[from.map_or(0, |(_, end)| end)..];
    // The end is there as it was, or somebody changed what comes after its first line.
    if let Some(text) = text.trim_ascii_end().strip_suffix(below.trim_ascii_end()) {
        if text.is_empty() || text.ends_with(b"\n") {
            return text.trim_ascii();
        }
    }
    let line = below.split(|&b| b == b'\n').next().unwrap_or_default();
    let to = find(text, line).last().map_or(text.len(), |(at, _)| at);
    text[..to].trim_ascii()
}

/// Writes what the editor is to show, and gives each path with the line to begin with.
fn show(works: &mut [Work]) -> Did<Vec<(PathBuf, usize)>> {
    let mut args = Vec::new();
    for work in works.iter_mut() {
        let made = work.path.parent().map_or(Ok(()), fs::create_dir_all);
        let made = made.and_then(|()| {
            let (text, line, around) = draft(work)?;
            let (mut file, path) = beside(&work.path)?;
            args.push((path.clone(), line));
            work.draft = Some(Draft { path, around });
            file.write_all(&text)
        });
        if let Err(e) = made {
            return fail(format!(
                "Failed to write beside '{}': {}",
                safe(&work.path.to_string_lossy()),
                bu_sys::errno::reason(&e)
            ));
        }
    }
    Ok(args)
}

fn by_hand(works: &mut [Work]) -> Did<u8> {
    let shown = show(works).and_then(|args| run_editor(&args));
    if let Err(status) = shown {
        // Nobody has saved a change that is to be kept.
        for draft in works.iter().filter_map(|work| work.draft.as_ref()) {
            let _ = fs::remove_file(&draft.path);
        }
        return Err(status);
    }
    let mut status = 0;
    for work in works.iter() {
        let Some(Draft {
            path: beside,
            around,
        }) = &work.draft
        else {
            continue;
        };
        let text = match fs::read(beside) {
            Ok(text) => text,
            Err(e) => {
                bu_sys::eprintln!(
                    "Failed to read '{}': {}",
                    safe(&beside.to_string_lossy()),
                    bu_sys::errno::reason(&e)
                );
                status = 1;
                continue;
            }
        };
        let text = kept(around, &text);
        if text.is_empty() {
            bu_sys::eprintln!(
                "{}: after editing, new contents are empty, not writing file.",
                safe(&work.path.to_string_lossy())
            );
            // The folder was made for the file beside it.
            let _ = fs::remove_file(beside);
            if !work.whole && fs::symlink_metadata(&work.path).is_err() {
                let _ = work.path.parent().map(fs::remove_dir);
            }
            continue;
        }
        if write(work, text).is_err() {
            bu_sys::eprintln!(
                "What was edited is kept in '{}'.",
                safe(&beside.to_string_lossy())
            );
            status = 1;
            continue;
        }
        let _ = fs::remove_file(beside);
    }
    Ok(status)
}

/// Runs the user's editor, or else one that is there.
fn run_editor(files: &[(PathBuf, usize)]) -> Did<()> {
    let names = ["SYSTEMD_EDITOR", "EDITOR", "VISUAL"];
    let own = names.iter().find_map(env::var_os);
    let own = own.filter(|editor| !editor.is_empty());
    let own = own.and_then(|editor| bu_page::command(&editor).ok());
    let usual = ["editor", "nano", "vim", "vi"].map(Command::new);
    for mut editor in own.into_iter().chain(usual) {
        if let [(_, line)] = files {
            let program = Path::new(editor.get_program()).file_name();
            let known = [
                "editor", "nano", "vim", "vi", "emacs", "micro", "nvim", "vim.tiny",
            ];
            if known.iter().any(|name| program == Some(name.as_ref())) {
                editor.arg(format!("+{line}"));
            }
        }
        editor.args(files.iter().map(|(path, _)| path));
        match editor.status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(_) => return fail("The editor failed, and nothing was changed."),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                let program = safe(&editor.get_program().to_string_lossy());
                bu_sys::eprintln!("Failed to run {program}: {}", bu_sys::errno::reason(&e));
            }
        }
    }
    fail("Cannot edit units, no editor available. Please set either $SYSTEMD_EDITOR, $EDITOR or $VISUAL.")
}

#[test]
fn only_what_stands_between_the_lines_is_kept() {
    let path = "/nowhere/web.service.d/override.conf".into();
    let (text, line, around) = draft(&Work::new(path, Vec::new(), false)).unwrap();
    let text = String::from_utf8(text).unwrap();
    let kept = |text: &str| String::from_utf8_lossy(kept(&around, text.as_bytes())).into_owned();
    assert_eq!(kept(&text), "");
    let with = |mine: &str| {
        let mut lines: Vec<_> = text.lines().collect();
        lines.insert(line - 1, mine);
        lines.join("\n")
    };
    let mine = "[Unit]\n# mine\nAfter=db.service";
    assert_eq!(kept(&with(mine)), mine);
    assert_eq!(kept("[Unit]"), "[Unit]");
    // The same lines in the person's own text end nothing.
    for own in [
        format!("[Unit]\n{BELOW}\nAfter=db.service"),
        format!("[Unit]\nDescription={BELOW}\nAfter=db.service"),
        format!("[Unit]\n{ABOVE}\nAfter=db.service"),
    ] {
        assert_eq!(kept(&with(&own)), own);
        assert_eq!(kept(&(with(&own) + "\nmore")), own);
    }
}

#[test]
fn a_file_with_the_lines_of_a_draft_stays_whole() {
    let dir = std::env::temp_dir().join(format!("systemctl-edit-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("override.conf");
    let own = format!("[Unit]\n{ABOVE}\n{BELOW}\nAfter=db.service\n");
    fs::write(&path, &own).unwrap();
    let source = dir.join("web.service");
    fs::write(&source, b"[Unit]\n\nDescription=\xff\n").unwrap();
    let rights = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
    let set = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    set(&path, 0o640);
    set(&source, 0o600);
    let mut work = Work::new(path.clone(), vec![source.clone()], false);
    let (text, _, around) = draft(&work).unwrap();
    assert_eq!(kept(&around, &text), own.trim_end().as_bytes());
    // The rights stay, and the draft has fewer.
    let args = show(std::slice::from_mut(&mut work)).unwrap();
    assert_eq!(rights(&args[0].0), 0o600);
    write(&work, b"[Unit]").unwrap();
    assert_eq!(rights(&path), 0o640);
    // A new file does not show more than what it is made from.
    let new = Work::new(dir.join("new.conf"), vec![source], false);
    write(&new, b"[Unit]").unwrap();
    assert_eq!(rights(&new.path), 0o600);
    // One in the place of a link has not the rights of what the link leads to.
    let theirs = dir.join("theirs.service");
    fs::write(&theirs, b"[Unit]\n").unwrap();
    set(&theirs, 0o666);
    let link = dir.join("linked.service");
    std::os::unix::fs::symlink(&theirs, &link).unwrap();
    let work = Work::new(link.clone(), vec![theirs], true);
    write(&work, b"[Unit]").unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_file());
    assert_eq!(rights(&link), 0o644);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn an_instance_has_a_file_of_its_own() {
    let name = |unit: &str, file: &str| {
        let unit = Name::new(unit).unwrap();
        file_name(&unit, Some(&PathBuf::from(file))).to_string()
    };
    assert_eq!(name("a@x.service", "/usr/lib/a@.service"), "a@x.service");
    assert_eq!(name("b@x.service", "/usr/lib/a@.service"), "a@x.service");
    assert_eq!(name("a@.service", "/usr/lib/a@.service"), "a@.service");
    assert_eq!(name("b.service", "/usr/lib/a.service"), "a.service");
}
