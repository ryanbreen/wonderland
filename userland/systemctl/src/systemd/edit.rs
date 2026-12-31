//! `edit`: a drop-in or a unit file in the user's editor, or from the standard input.
use super::{fail, files, manager::Manager, other, Did, Options};
use crate::safe;
use bu_unit::{How, Name, Problem, Units};
use std::{
    env, fs,
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::OpenOptionsExt,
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
    beside: Option<PathBuf>,
}

pub fn edit(o: &Options, words: &[&str]) -> Did<u8> {
    if o.host.is_some() {
        return fail("Cannot edit units remotely.");
    }
    let person = io::stdin().is_terminal() && io::stdout().is_terminal();
    if !o.stdin && !person {
        return fail("Cannot edit units interactively if not on a tty.");
    }
    if o.global && o.runtime {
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
    let units = match Units::new(None, files::scope(o)) {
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
            Err(Problem::Missing(_)) => {
                let user = if o.user { " --user" } else { "" };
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
        works.push(if o.full {
            let sources: Vec<_> = sources.into_iter().take(1).collect();
            let file = sources.first().and_then(|path| path.file_name());
            Work {
                path: folder.join(file.unwrap_or(unit.as_str().as_ref())),
                sources,
                beside: None,
            }
        } else {
            Work {
                path: folder.join(format!("{unit}.d")).join(&drop_in),
                sources,
                beside: None,
            }
        });
    }
    let done = if o.stdin {
        from_input(&works)
    } else {
        let done = by_hand(o, &mut works);
        for work in &works {
            if let Some(path) = &work.beside {
                let _ = fs::remove_file(path);
            }
        }
        done
    };
    let status = done?;
    if o.global || o.no_reload || super::offline() || (!o.user && !super::booted()) {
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
    for work in works {
        write(&work.path, &text)?;
    }
    Ok(0)
}

/// Has the file with this name, or none, and never half of it.
fn write(path: &Path, text: &[u8]) -> Did<()> {
    let mut text = text.trim_ascii().to_vec();
    text.push(b'\n');
    let result = path
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| {
            let (mut file, beside) = beside(path)?;
            let done = file.write_all(&text).and_then(|()| file.sync_all());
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

/// A new file in the same folder. Units are read by everybody.
fn beside(path: &Path) -> io::Result<(fs::File, PathBuf)> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    for n in 0..100 {
        let own = format!(".#{name}.{}.{n}", std::process::id());
        let at = path.with_file_name(own);
        let file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .open(&at);
        match file {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
            Ok(file) => return Ok((file, at)),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

/// What the editor shows first, and the line with which it begins.
fn draft(o: &Options, work: &Work) -> io::Result<(Vec<u8>, usize)> {
    let old = match fs::read(&work.path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        other => other?,
    };
    if o.full {
        let text = match work.sources.first() {
            Some(path) if old.is_empty() => fs::read(path)?,
            _ => old,
        };
        return Ok((text, 1));
    }
    let mut text = format!("### {}\n{ABOVE}\n\n", work.path.display()).into_bytes();
    text.extend(old);
    text.extend(format!("\n\n{BELOW}\n").bytes());
    for path in work.sources.iter().filter(|path| **path != work.path) {
        text.extend(format!("\n### {}\n", path.display()).bytes());
        for line in String::from_utf8_lossy(&fs::read(path)?).lines() {
            let gap = if line.is_empty() { "" } else { " " };
            text.extend(format!("#{gap}{line}\n").bytes());
        }
    }
    Ok((text, 4))
}

/// What of the edited text is for the file.
fn kept(o: &Options, text: &str) -> String {
    if o.full {
        return text.trim().into();
    }
    let above = text.find(ABOVE).map_or(0, |at| at + ABOVE.len());
    let text = &text[above..];
    let below = text.find(BELOW).unwrap_or(text.len());
    text[..below].trim().into()
}

fn by_hand(o: &Options, works: &mut [Work]) -> Did<u8> {
    let mut args = Vec::new();
    for work in works.iter_mut() {
        let made = work.path.parent().map_or(Ok(()), fs::create_dir_all);
        let made = made.and_then(|()| {
            let (text, line) = draft(o, work)?;
            let (mut file, path) = beside(&work.path)?;
            work.beside = Some(path.clone());
            file.write_all(&text)?;
            // An editor goes to the first place with this, if it is given one file.
            Ok((path, line))
        });
        match made {
            Ok((path, line)) => args.push((path, line)),
            Err(e) => {
                return fail(format!(
                    "Failed to write beside '{}': {}",
                    safe(&work.path.to_string_lossy()),
                    bu_sys::errno::reason(&e)
                ))
            }
        }
    }
    run_editor(&args)?;
    let mut status = 0;
    for work in works.iter() {
        let Some(beside) = &work.beside else {
            continue;
        };
        let text = match fs::read(beside) {
            Ok(text) => String::from_utf8_lossy(&text).into_owned(),
            Err(e) => {
                return fail(format!(
                    "Failed to read '{}': {}",
                    safe(&beside.to_string_lossy()),
                    bu_sys::errno::reason(&e)
                ))
            }
        };
        let text = kept(o, &text);
        if text.is_empty() {
            bu_sys::eprintln!(
                "{}: after editing, new contents are empty, not writing file.",
                safe(&work.path.to_string_lossy())
            );
            // The folder was made for the file beside it.
            let _ = fs::remove_file(beside);
            if !o.full && fs::symlink_metadata(&work.path).is_err() {
                let _ = work.path.parent().map(fs::remove_dir);
            }
            continue;
        }
        if write(&work.path, text.as_bytes()).is_err() {
            status = 1;
        }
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
    let o = Options::default();
    let work = Work {
        path: "/nowhere/web.service.d/override.conf".into(),
        sources: Vec::new(),
        beside: None,
    };
    let (text, line) = draft(&o, &work).unwrap();
    let text = String::from_utf8(text).unwrap();
    assert_eq!(kept(&o, &text), "");
    let mut lines: Vec<_> = text.lines().collect();
    lines.insert(line - 1, "[Unit]\n# mine\nAfter=db.service");
    assert_eq!(
        kept(&o, &lines.join("\n")),
        "[Unit]\n# mine\nAfter=db.service"
    );
    assert_eq!(kept(&o, "[Unit]"), "[Unit]");
}
