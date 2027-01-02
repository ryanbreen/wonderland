//! POSIX.1-2024 vi and ex. view starts vi with the readonly option set, and vimdiff with its files
//! beside each other and compared.
//! Vim reference manual visual.txt and undo.txt define the extensions.
#![forbid(unsafe_code)]
mod again;
mod ahead;
mod beside;
mod beyond;
mod cindent;
mod compare;
mod complete;
mod console;
mod count;
#[cfg(test)]
mod crash;
mod digraph;
mod display;
mod edit;
#[cfg(test)]
mod event_tests;
#[cfg(test)]
mod fold_tests;
mod format;
mod infos;
mod insert;
mod layout;
mod line_window;
#[cfg(test)]
mod menu_tests;
mod menus;
mod motion;
mod mouse;
mod nesting;
mod notice;
mod object;
#[cfg(test)]
mod odd_tests;
mod operate;
mod pager;
mod paint;
mod pairs;
mod places;
mod popups;
#[cfg(test)]
mod program_tests;
mod prompt;
mod prompt_text;
#[cfg(test)]
mod random;
#[cfg(test)]
mod random_calls;
mod reindent;
mod rows;
mod scripted;
mod scripts;
mod select;
mod spelling;
mod status;
mod styles;
mod terminal;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_tests;
mod texts;
mod typing;
mod watch;
mod windows;
use bu_diag::Diagnostics;
use bu_lines::{Editor, Options};
use bu_opt::{Arg, OptionValue, Spec};
use bu_screen::{Decoder, Input, Key};
use bu_sys::signal::{self, SIGINT, SIGQUIT};
use console::{Console, ExOutput};
use edit::Visual;
use mouse::{Act, Button, Event};
use pager::{After, Pager};
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Read, Write},
    os::fd::AsFd,
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};
use windows::Opening;

/// What :help shows, by the names of its files. Those but the first come from the manual pages:
/// scripts/help-text.py.
const MANUAL: &[(&str, &str)] = &[
    ("help.txt", include_str!("help/help.txt")),
    ("vi.txt", include_str!("help/vi.txt")),
    ("ex.txt", include_str!("help/ex.txt")),
    ("vimscript.txt", include_str!("help/vimscript.txt")),
    ("index.txt", include_str!("help/index.txt")),
];
const HELP: &str = "Use i to type, Escape to finish, :w to save and :q to quit.
In ex, enter line commands or type visual to start screen editing.
view starts read-only. Use :w! for an explicit write. vimdiff is vi -d.
  -o[N]        open N windows, or one for each file, one above the other
               (vi, view)
  -O[N]        the same, side by side (vi, view)
  -p[N]        the same, each on a tab page (vi, view)
  -d           compare the files, each in its own window beside the others, or with -o one
               above the other (vi, view)
  -c COMMAND   run COMMAND once the first file is open
  +COMMAND     the same; +LINE goes to that line
  --cmd COMMAND
               run COMMAND before the startup files are read
  --clean      read no startup file and nothing in ~/.vim, and start as for a user who
               has none
  -S FILE      run the commands in FILE once the first file is open
  -r, -L       recover saved edits, or list available recovery files
  -t TAG       open the definition named by TAG
  -q [FILE]    read the errors in FILE, or in the file that the option errorfile names, and
               go to the first one
  -e, -E       start in ex, where -s suppresses prompts and notices (vi, view)
  -i FILE      keep histories, registers, and marks for the next session in FILE and not
               in ~/.viminfo, or with NONE not at all
  -b           read and write files as they are, without a newline that is missing
               at the end, line ends of other systems, or encodings
  -n           keep no copy of unsaved text for -r
  -N           take the lines of the -u file as those of the other startup files
  -m           do not write files, until the option write is set
  -M           the same, and do not change text, until modifiable is set
  -R           require an explicit override to write the current file
  -s           suppress prompts and notices (ex)
  -s SCRIPT    read typed keys from SCRIPT first (vi, view)
  -u FILE      read FILE at the start and no other startup file; NONE reads none,
               and DEFAULTS starts as for a user who has none
  -v           start in screen mode, as vi does
  -w ROWS      set the scrolling window
  -w FILE      append typed keys to FILE
  -W FILE      write typed keys to FILE
  -Z           run no command of the shell, and do not stop at Ctrl-Z
  --ttyfail    end with an error if input or output is no terminal
  -h, -?, --help
               show this guide
  --version    identify this build
  -f, --nofork, --literal, --noplugin, --not-a-term, -U FILE, -X
               change nothing, because what they ask for is always so
The file - is the text that comes through a pipe (vi, view). In ex, - is -s.
";
// Vim reads -s as a script of typed keys in screen mode and as silent mode in ex.
macro_rules! options {
    ($s:expr, $($more:tt)*) => {
        &[
            Spec::short_only("readonly", 'R'),
            Spec::short_only("compare", 'd'),
            $s,
            Spec::short_value("scriptout", 'W'),
            Spec::short_value("startup", 'u'),
            Spec::new("", Some('c'), Arg::Required),
            Spec::short_value("source", 'S'),
            // Vim has no long spelling for -w.
            Spec::short_value("window", 'w'),
            Spec::short_only("visual", 'v'),
            Spec::short_only("binary", 'b'),
            Spec::short_only("line", 'e'),
            // Vim's -E differs from -e only in the text that a pipe brings to a script.
            Spec::short_only("line", 'E'),
            Spec::short_only("restricted", 'Z'),
            Spec::new("cmd", None, Arg::Required),
            Spec::new("clean", None, Arg::Flag),
            // These ask for what is always so: no plug-ins, names of files as they are, no
            // process of its own, and no warning about what is no terminal.
            Spec::new("noplugin", None, Arg::Flag),
            Spec::new("literal", None, Arg::Flag),
            Spec::new("nofork", Some('f'), Arg::Flag),
            Spec::new("not-a-term", None, Arg::Flag),
            Spec::new("ttyfail", None, Arg::Flag),
            // The startup file of a window system.
            Spec::short_value("window file", 'U'),
            Spec::short_only("nocopy", 'n'),
            Spec::short_only("usual", 'N'),
            // There is no connection to an X server.
            Spec::short_only("local", 'X'),
            Spec::short_value("history", 'i'),
            Spec::short_only("unwritten", 'm'),
            Spec::short_only("unchanged", 'M'),
            Spec::short_only("recover", 'r'),
            Spec::short_only("recover", 'L'),
            Spec::new("tag", Some('t'), Arg::Required),
            Spec::short_value("errors", 'q'),
            Spec::new("help", Some('h'), Arg::Flag),
            Spec::short_only("help", '?'),
            Spec::new("version", None, Arg::Flag),
            $($more)*
        ]
    };
}
const EX_OPTIONS: &[Spec] = options!(Spec::short_only("silent", 's'),);
const VI_OPTIONS: &[Spec] = options!(
    Spec::short_value("scriptin", 's'),
    Spec::short_optional("rows", 'o'),
    Spec::short_optional("columns", 'O'),
    Spec::short_optional("pages", 'p'),
);
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("vi", env!("CARGO_PKG_VERSION"), argv)
}

/// Whether -e comes before any -s, which is another option in line mode.
fn has_line_mode(args: &[OsString]) -> bool {
    let mut args = args.iter().map(|word| word.as_bytes());
    while let Some(word) = args.next().filter(|&word| word != b"--") {
        if word == b"--cmd" {
            args.next();
            continue;
        }
        let Some(letters) = word
            .strip_prefix(b"-")
            .filter(|rest| !rest.starts_with(b"-"))
        else {
            continue;
        };
        for (at, letter) in letters.iter().enumerate() {
            match letter {
                b'e' | b'E' => return true,
                b's' => return false,
                b'o' | b'O' | b'p' => break,
                b'W' | b'u' | b'U' | b'c' | b'S' | b'w' | b't' | b'i' | b'q' => {
                    if at + 1 == letters.len() {
                        args.next();
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    false
}

type Words<'a> = (Vec<OptionValue<'a>>, Vec<&'a OsStr>);

/// The options and the files. +COMMAND is another spelling of -c COMMAND, can
/// stand between the files, and keeps its place among the options.
fn words<'a>(table: &[Spec], args: &'a [OsString]) -> Result<Words<'a>, OsString> {
    let (mut options, mut files) = (Vec::new(), Vec::new());
    let mut rest = args;
    loop {
        let (part, result) = bu_opt::getopt_leading(table, rest);
        result?;
        let at = rest.len() - part.operands.len();
        let value = part.options.last().and_then(|o| o.value);
        let ended = at > 0 && rest[at - 1] == "--" && value.is_none_or(|v| v != "--");
        options.extend(part.options);
        if ended {
            files.extend(part.operands);
            return Ok((options, files));
        }
        let Some(&word) = part.operands.first() else {
            return Ok((options, files));
        };
        match word.as_bytes().strip_prefix(b"+") {
            Some(command) => options.push(OptionValue {
                name: "",
                value: Some(match command {
                    b"" => OsStr::new("$"),
                    _ => OsStr::from_bytes(command),
                }),
            }),
            None if word == "-" => options.push(OptionValue {
                name: "input",
                value: Some(word),
            }),
            None => files.push(word),
        }
        rest = &rest[at + 1..];
    }
}

pub fn run_with_args(
    name: &str,
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let line_mode = name == "ex" || has_line_mode(&args);
    let mut visual = !line_mode;
    let mut input = false;
    let mut silent = false;
    let mut recover = false;
    let mut ttyfail = false;
    let mut tag = None;
    let mut keys = Vec::new();
    let mut record = None;
    let table = if line_mode { EX_OPTIONS } else { VI_OPTIONS };
    // Without a word after it, -q is about the file that an option names.
    let default = [&args[..], &[OsString::new()]].concat();
    let (options, files) = match words(table, &args) {
        Ok(words) => words,
        Err(err) => match words(table, &default) {
            Ok(words) if words.0.last().is_some_and(|last| last.name == "errors") => words,
            _ => return diag.usage_os(&err, 1),
        },
    };
    let mut files: Vec<OsString> = files.into_iter().map(OsStr::to_owned).collect();
    let mut opts = Options {
        version,
        ex: true,
        readonly: name == "view",
        ..Default::default()
    };
    let mut initial = Vec::new();
    let mut settings = Vec::new();
    let mut windows = None;
    let mut compares = name == "vimdiff";
    let mut kept = None;
    let mut errors = None;
    for opt in options {
        // A script file name must be its own argument, and a session records
        // to one script output: vim refuses the second before opening it.
        // Digits joined to -w still set the window.
        let script = match (opt.name, opt.value) {
            ("scriptin" | "scriptout", Some(value)) => Some(value),
            ("window", Some(value)) if !value.as_bytes().iter().all(u8::is_ascii_digit) => {
                Some(value)
            }
            _ => None,
        };
        if let Some(value) = script {
            if let Some(word) = joined(&args, value) {
                let mut reason = b"garbage after option argument: \"".to_vec();
                reason.extend_from_slice(word.as_bytes());
                reason.push(b'"');
                return diag.usage_os(std::ffi::OsStr::from_bytes(&reason), 1);
            }
            if opt.name != "scriptin" && record.is_some() {
                let letter = if opt.name == "scriptout" {
                    b"W "
                } else {
                    b"w "
                };
                let prefix = [b"Attempt to open script file again: \"-", &letter[..]].concat();
                return refuse(&prefix, value);
            }
        }
        match opt.name {
            "help" => {
                let flags = if line_mode {
                    "[-s|-|-v] "
                } else {
                    "[-s SCRIPT] [-o[N]|-O[N]|-p[N]] "
                };
                return diag.help(
                    &format!("Usage: {name} [-bemMnNrRZ] {flags}[--clean] [--cmd COMMAND] [-c COMMAND] [-t TAG|-q [FILE]] [-u FILE] [-w ROWS|-w FILE] [-W FILE] [FILE ...|-]\n{HELP}"),
                    0,
                );
            }
            "version" => return diag.version(version, 0),
            "readonly" => opts.readonly = true,
            "compare" => compares = true,
            "binary" => settings.push("set binary"),
            "unwritten" => settings.push("set nowrite"),
            "unchanged" => settings.push("set nowrite nomodifiable"),
            "silent" => silent = true,
            "input" if line_mode => silent = true,
            "input" if input => return too_many(&diag, "-"),
            "input" => input = true,
            "line" => visual = false,
            "nocopy" => settings.push("set updatecount=0"),
            "usual" => opts.usual = true,
            "local" | "literal" | "nofork" | "not-a-term" | "window file" => {}
            "restricted" => opts.restricted = true,
            // The one that there is here marks brackets.
            "noplugin" => opts.before.push(b"set noloadplugins".to_vec()),
            "cmd" => opts.before.push(opt.value.unwrap().as_bytes().to_vec()),
            "clean" => {
                opts.startup = Some("DEFAULTS".into());
                opts.clean = true;
                kept = kept.or(Some(OsStr::new("NONE")));
            }
            "ttyfail" => ttyfail = true,
            "history" => kept = opt.value,
            "startup" => opts.startup = opt.value.map(OsStr::to_owned),
            "scriptin" => {
                let path = opt.value.unwrap();
                match std::fs::read(path) {
                    Ok(bytes) => keys.extend(bytes),
                    Err(_) => return refuse(b"Cannot open for reading: \"", path),
                }
            }
            // Vim takes -w with digits as the window, and otherwise as a
            // script output that it appends to, where -W replaces it.
            "window" if !opt.value.unwrap().as_bytes().iter().all(u8::is_ascii_digit) => {
                let path = opt.value.unwrap();
                match std::fs::File::options()
                    .append(true)
                    .create(true)
                    .open(path)
                {
                    Ok(file) => record = Some(file),
                    Err(_) => return refuse(b"Cannot open for script output: \"", path),
                }
            }
            "scriptout" => {
                let path = opt.value.unwrap();
                match std::fs::File::create(path) {
                    Ok(file) => record = Some(file),
                    Err(_) => return refuse(b"Cannot open for script output: \"", path),
                }
            }
            "window" => {
                opts.window = opt
                    .value
                    .and_then(|s| s.to_str()?.parse().ok())
                    .filter(|&n| n > 0);
                if opts.window.is_none() {
                    return diag.error("-w requires a positive window size", 1);
                }
            }
            "" => initial.push(opt.value.unwrap().as_bytes().to_vec()),
            "source" => {
                let name = Editor::escaped(opt.value.unwrap().as_bytes());
                initial.push([b"source ", &name[..]].concat());
            }
            "rows" | "columns" | "pages" => {
                let how = match opt.name {
                    "rows" => Opening::Rows,
                    "columns" => Opening::Columns,
                    _ => Opening::Pages,
                };
                let count = opt.value.map(|value| value.to_str()?.parse().ok());
                match count {
                    Some(None) => {
                        return diag.error("the number after -o, -O, or -p is not valid", 1);
                    }
                    count => windows = Some((how, count.flatten())),
                }
            }
            "visual" => visual = true,
            "recover" => recover = true,
            "errors" => errors = opt.value,
            "tag" if tag.is_none() => tag = opt.value,
            "tag" => return diag.error("Only one -t tag is allowed", 1),
            _ => unreachable!(),
        }
    }

    if compares {
        // Vim's reference manual, start-vimdiff: a folder has a file with the name of the first.
        let name = files.first().and_then(|file| Path::new(file).file_name());
        if let Some(name) = name.map(OsStr::to_owned) {
            for file in files
                .iter_mut()
                .skip(1)
                .filter(|file| Path::new(file).is_dir())
            {
                *file = Path::new(file).join(&name).into();
            }
        }
    }
    if let Some(file) = files.first().filter(|_| input || errors.is_some()) {
        if errors.is_some() {
            let reason = [b"too many files with -q: \"", file.as_bytes(), b"\""].concat();
            return diag.usage_os(OsStr::from_bytes(&reason), 1);
        }
        return too_many(&diag, file);
    }
    if ttyfail && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return diag.error("with --ttyfail, input and output have to be a terminal", 1);
    }
    // Text that is not saved is kept when nobody reads the output any more.
    if let Err(e) = bu_sys::ignore_sigpipe() {
        return diag.error(e, 1);
    }
    opts.script = silent || (!visual && !io::stdin().is_terminal());
    if !opts.script {
        opts.prompt = Some(b":".to_vec())
    }

    let script = opts.script;
    let restricted = opts.restricted;
    if restricted {
        // The shell that Ctrl-Z would lead to is out of reach on the lines of ex too.
        let ignored = signal::sigaction(signal::SIGTSTP, Some(&signal::Sigaction::ignore()), None);
        if let Err(e) = ignored {
            return diag.error(bu_diag::file_error(&e), 1);
        }
    }
    let mut editor = Editor::new(opts);
    editor.manual = MANUAL;
    if let Some(file) = &record {
        match file.try_clone() {
            Ok(copy) => editor.record_input(copy),
            Err(e) => return diag.error(bu_diag::file_error(&e), 1),
        }
    }
    let list = recover && files.is_empty() && tag.is_none();
    if silent && visual && !list {
        return diag.error("-s and -v cannot be combined", 1);
    }
    // The startup files see the names. One of them can go to another folder, or name others.
    let known = |editor: &mut Editor| {
        let names = files.iter().map(|s| s.as_bytes().to_vec()).collect();
        editor.arguments(names, recover);
    };
    if !list && tag.is_none() {
        known(&mut editor);
    }
    // The startup files see how large the screen is.
    let size = match visual {
        true => bu_sys::terminal::window_size(std::os::fd::AsFd::as_fd(&io::stdout())).ok(),
        false => None,
    };
    let size = size.map(|size| (usize::from(size.ws_row), usize::from(size.ws_col)));
    let size = size.filter(|&(rows, cols)| rows > 0 && cols > 0);
    if let Some((rows, cols)) = size {
        editor.set_screen(rows);
        editor.cols = Some(cols);
    }
    if compares {
        editor.is_to_compare(true);
    }
    if let Err(e) = editor.initialize(visual, &mut io::stdout()) {
        return diag.error(e, 1);
    }
    if compares {
        editor.is_to_compare(false);
        let how = match editor.compares_across() {
            true => Opening::Columns,
            false => Opening::Rows,
        };
        windows = windows.or(Some((how, None)));
    }
    for setting in settings {
        if let Err(e) = editor.command(setting.as_bytes(), &mut io::empty(), &mut io::sink()) {
            return diag.error(e, 1);
        }
    }
    if list {
        // A startup file can name the folders of the copies.
        return match editor.list_recovery(&mut io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => diag.error(e, 1),
        };
    }
    if editor.done() {
        return editor.exit.unwrap_or(0).into();
    }
    if let Some(file) = errors {
        let mut said = Vec::new();
        if let Err(e) = editor.first_errors(file.as_bytes(), &mut said) {
            if !silent {
                said.extend([&editor.explain(e)[..], b"\n"].concat());
                let _ = io::stdout().write_all(&said);
            }
            return ExitCode::from(3);
        }
        initial.insert(0, b"cc".to_vec());
    }
    editor.opens_nothing = files.is_empty() && tag.is_none();
    if !silent {
        editor.recall(kept);
    }
    let warning = editor.take_note();
    // A file starts at its first line on the screen, and at its last one without it.
    editor.ask = visual;
    let console = Rc::new(Console::new(keys, record, restricted));
    console::save_at_panic();
    if visual {
        editor.asker = Some(console.clone());
    }
    (editor.opening, editor.first) = (true, true);
    // The commands of an event can type keys, and what they say is seen when the screen is there.
    editor.typist = Some(Box::new(Visual::typist()));
    let mut told = Vec::new();
    if let Some(tag) = tag {
        // This comes first, because without it the first file of the list is opened next.
        if let Err(e) = editor.go_to_tag(tag.as_bytes(), 1, false, &mut told) {
            return match console.end(e) {
                Some(status) => status,
                None => diag.error(e, 1),
            };
        }
    }
    let named = tag.is_none().then(|| editor.first_argument()).flatten();
    if tag.is_some() {
        known(&mut editor);
    }
    if let Some(file) = named {
        let result = if recover {
            editor.recover(&file, true)
        } else {
            editor.open(&file, &mut told)
        };
        let file = OsStr::from_bytes(&file);
        if let Err(e) = result {
            return match console.end(e) {
                Some(status) => status,
                // Measured: with -s nothing is said of it, and ex has another status than vi.
                None if recover && silent => ExitCode::from(2),
                None => {
                    let status = diag.operand(file, e);
                    if recover && !visual {
                        ExitCode::from(2)
                    } else {
                        status
                    }
                }
            };
        }
    }
    if input {
        if io::stdin().is_terminal() {
            let wait = format!("{name}: Reading the text from the terminal, up to Ctrl-D\n");
            let _ = io::stdout().write_all(wait.as_bytes());
        }
        let mut data = Vec::new();
        if let Err(e) = io::stdin().lock().read_to_end(&mut data) {
            return diag.error(bu_diag::file_error(&e), 1);
        }
        editor.open_input(data);
    }
    if !visual && io::stdout().write_all(&told).is_err() {
        return diag.error("cannot write", 1);
    }
    if script {
        editor.first = false;
        let status = editor.session(None, &initial);
        editor.leave(&mut io::stdout());
        return status.into();
    }
    if files.len() > 1 {
        if let Err(e) = writeln!(io::stdout(), "{} files to edit", files.len()) {
            return diag.error(bu_diag::write_error(&e), 1);
        }
    }
    let placed = tag.is_some() || editor.went.is_some();
    let mut vi = Visual::new(editor);
    if let Some(size) = size {
        vi.screen = size;
        vi.fit();
    }
    let mut note = vi.editor.take_note();
    if let Some((how, count)) = windows {
        // A command of a startup file can have gone to another folder.
        let files = vi.editor.argument_names().to_vec();
        let opened = vi.open_windows(how, count, &files);
        if vi.editor.aborted {
            return console.end(bu_lines::REFUSED).unwrap_or(ExitCode::FAILURE);
        }
        if let Err(e) = opened {
            note = String::from_utf8_lossy(&vi.editor.explain(e)).into();
        } else if !matches!(how, Opening::Pages) && !vi.message.is_empty() {
            note = String::from_utf8_lossy(&vi.message).into();
        }
        if compares {
            vi.compare_all();
        }
    }
    vi.editor.note_down(note.as_bytes());
    // What is wrong with a startup file counts more than the size of the file.
    let note = if warning.is_empty() || !visual {
        note
    } else {
        warning
    };
    if !visual && !note.is_empty() {
        if let Err(e) = writeln!(io::stdout(), "{note}") {
            return diag.error(bu_diag::write_error(&e), 1);
        }
    }
    if files.is_empty() && !input && !placed {
        // The text without a name is entered before the commands of the command line, which
        // can go to a file.
        let mut said = Vec::new();
        for event in ["BufWinEnter", "BufEnter"] {
            vi.fire(event, &mut said);
        }
        match visual {
            true => told.append(&mut said),
            false => drop(io::stdout().write_all(&said)),
        }
    }
    vi.editor.first = false;
    let mut note = note.into_bytes();
    if visual && !told.is_empty() && !note.is_empty() {
        // What the size of the file is comes first where there is more to say.
        note.push(b'\n');
        told.splice(0..0, std::mem::take(&mut note));
    }
    if visual {
        vi.start(note, std::mem::take(&mut initial), !placed);
        vi.editor.opened();
        if !told.is_empty() {
            told.append(&mut vi.unseen);
            vi.unseen = told;
        }
    }
    let mut said = Vec::new();
    vi.fire("VimEnter", &mut said);
    vi.type_waiting(&mut said);
    match visual {
        true => vi.unseen.append(&mut said),
        false => drop(io::stdout().write_all(&said)),
    }
    while !vi.editor.done() {
        if !visual {
            // The line interface asks nothing, and it has no screen that types for it.
            vi.editor.ask = false;
            let status = if vi.editor.elsewhere.is_empty() {
                vi.editor.typist = Some(Box::new(Visual::typist()));
                vi.editor.session(None, &initial)
            } else {
                // The windows stay, and :quit closes them one by one.
                vi.line_session(&initial)
            };
            initial.clear();
            if !vi.editor.take_visual() {
                vi.editor.leave(&mut io::stdout());
                vi.remember();
                return status.into();
            }
            vi.editor.ask = true;
            vi.sync();
            vi.unsay();
        }
        let result = screen(&mut vi, &console);
        console.close();
        if !matches!(result, Ok(None)) && vi.editor.any_modified() {
            if let Err(e) = vi.editor.rescue() {
                let _ = writeln!(io::stderr(), "{e}");
            }
        }
        match result {
            Ok(Some(sig)) => {
                vi.editor.unmark();
                return console::die(sig);
            }
            Ok(None) => visual = false,
            Err(e) => return diag.error(e, 1),
        }
    }
    vi.locate();
    let _ = vi.run_command(|editor| {
        editor.leave(&mut io::stdout());
        Ok(())
    });
    vi.remember();
    vi.editor.exit.unwrap_or(0).into()
}

/// How long a screen stands while keys come faster than they can be shown.
const SHOWN_FOR: Duration = Duration::from_millis(40);

/// What is said for as long as a Ctrl-C would end a paste.
const PASTING: &str = "Pasting. Ctrl-C ends it";

/// What Vim asks for after output that covers the text.
const CONTINUE: &str = "Press ENTER or type command to continue";

fn acknowledge() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(CONTINUE.as_bytes())?;
    stdout.flush()
}

/// Stop until the shell lets the editor go on. Other programs can have changed files then.
fn stop(vi: &mut Visual, console: &Console) -> io::Result<()> {
    if console.restricted {
        return console.parts()?.suspend();
    }
    vi.editor.expect_changes();
    console.parts()?.suspend()?;
    let mut said = Vec::new();
    vi.look_around(&mut said);
    if !said.is_empty() {
        let rows = console.parts()?.tty.size().0;
        vi.print(&since_redraw(said), rows);
    }
    Ok(())
}

/// What was said after the screen was drawn again. Without that a line that was alone stays.
fn since_redraw(mut text: Vec<u8>) -> Vec<u8> {
    let mark = bu_lines::REDRAWN;
    if let Some(at) = text.windows(mark.len()).rposition(|part| part == mark) {
        let after = text.split_off(at + mark.len());
        text.truncate(at);
        let before = text.windows(mark.len()).rposition(|part| part == mark);
        let line = text[before.map_or(0, |at| at + mark.len())..].trim_ascii_end();
        return match after.is_empty() && !line.contains(&b'\n') {
            true => line.to_vec(),
            false => after,
        };
    }
    text
}

/// Wait for a key, while programs that run beside the editor can say something. `news` is set
/// where one of them did.
fn wait_with_jobs(
    console: &Console,
    parts: &mut console::Parts,
    vi: &mut Visual,
    time: Duration,
    news: &mut bool,
) -> io::Result<Input> {
    let start = Instant::now();
    let stdin = io::stdin();
    let mut keys = bu_sys::isatty(AsFd::as_fd(&stdin)).then(|| AsFd::as_fd(&stdin));
    let mut typed = false;
    loop {
        let input = console.input(parts, Duration::ZERO, vi.key_patience())?;
        if input != Input::Timeout {
            return Ok(input);
        }
        if typed {
            // There is something about this terminal that nobody can wait for.
            keys = None;
        }
        *news = vi.editor.has_job_news();
        let left = time.saturating_sub(start.elapsed());
        if *news || left.is_zero() {
            return Ok(input);
        }
        // Keys that cannot be waited for with the others are looked for often.
        let left = if keys.is_some() {
            left
        } else {
            left.min(Duration::from_millis(10))
        };
        typed = !vi.editor.wait_for_jobs(left, keys);
    }
}

fn screen(vi: &mut Visual, console: &Console) -> io::Result<Option<i32>> {
    let mut previous = Vec::<Vec<u8>>::new();
    let mut ring = false;
    let mut drawn = false;
    // Since when there is something that is not drawn yet.
    let mut behind = None;
    // Whether that is the text, and not only the line that is being typed.
    let mut stale = false;
    let mut unkept = false;
    let mut started = false;
    // Where the cursor was drawn, if nothing but a timer had its turn since.
    let mut waited = None;
    let mut at = (0, 0);
    // When the copy went to the disk last.
    let mut copied = Instant::now();
    vi.line_mode = false;
    vi.editor.keep_copy(0);
    while !vi.editor.done() && !vi.line_mode {
        let mut own = console.parts()?;
        let parts = &mut *own;
        if let Some(signal) = parts.signal {
            return Ok(Some(signal));
        }
        // What the commands of the command line said.
        let unseen = std::mem::take(&mut vi.unseen);
        if !unseen.is_empty() {
            vi.print(&since_redraw(unseen), parts.tty.size().0);
        }
        let takes_menus = parts.screen.is_some() && !parts.decoder.in_paste();
        if takes_menus {
            vi.show_next_menu();
        }
        // Which byte the key Delete sends, if it is one that Backspace can send too.
        parts.decoder.delete = match vi.editor.value("t_kD") {
            &[key @ (8 | 127)] => Some(key),
            _ => None,
        };
        // With more keys to come, a few screens a second are enough.
        let late = behind.is_some_and(|since: Instant| since.elapsed() >= SHOWN_FOR);
        let mut early = None;
        if drawn && !late && parts.screen.is_some() && !parts.decoder.in_paste() {
            let input = console.input(parts, Duration::ZERO, vi.key_patience())?;
            early = Some(input).filter(|input| *input != Input::Timeout);
        }
        let asks = vi.asking.is_some();
        // The text shows before a line that is typed over it.
        let waits = !(asks && stale);
        let skips = waits && matches!(&early, Some(Input::Key(key)) if vi.skip_frame(key));
        stale = skips && !asks;
        behind = skips.then(|| behind.unwrap_or_else(Instant::now));
        if early.is_none() && parts.screen.is_some() && !parts.decoder.in_paste() {
            let mut said = Vec::new();
            if !std::mem::replace(&mut started, true) {
                vi.touched();
                vi.watch_key(&mut said);
            }
            // With keys that wait already there is no rest.
            let input = console.input(parts, Duration::ZERO, vi.key_patience())?;
            early = Some(input).filter(|input| *input != Input::Timeout);
            if early.is_none() && vi.watch_rest(&mut said) {
                if vi.editor.done() {
                    break;
                }
                unkept = true;
            }
            if !said.is_empty() {
                vi.print(&since_redraw(said), parts.tty.size().0);
            }
        }
        if !skips && std::mem::take(&mut unkept) {
            if let Some(e) = vi.editor.keep_copy(0).filter(|_| vi.message.is_empty()) {
                vi.say(e);
            }
        }
        if let Some(active) = parts.screen.as_mut().filter(|_| !skips) {
            drawn = true;
            let (rows, cols) = parts.tty.size();
            bu_lines::begin_work();
            let before = vi.screen;
            let (mut lines, mut row, mut col) = vi.frame(rows, cols);
            if before != (rows, cols) && before.0 > 0 && vi.editor.awaits("VimResized") {
                let mut said = Vec::new();
                vi.fire("VimResized", &mut said);
                vi.print(&since_redraw(said), rows);
                (lines, row, col) = vi.frame(rows, cols);
            }
            if takes_menus && vi.show_next_menu() {
                // An event that came since the last key asked for it.
                (lines, row, col) = vi.frame(rows, cols);
            }
            if vi.inserting && vi.editor.flag("slowopen") && previous.len() == lines.len() {
                for (i, line) in lines.iter_mut().enumerate() {
                    if i + 1 != row && i + 1 != rows {
                        line.clone_from(&previous[i]);
                    }
                }
            }
            if vi.editor.flag("slowopen") {
                previous.clone_from(&lines);
            } else {
                previous.clear();
            }
            ring |= std::mem::take(&mut vi.alert);
            if ring && !vi.editor.flag("visualbell") {
                active.bell();
            }
            if bu_lines::end_work() {
                parts.tty.raw()?;
            }
            // A timer that changes nothing that is seen leaves the terminal alone.
            if waited.take() != Some((row, col)) || ring || parts.stale || parts.drawn != lines {
                active.draw_at(rows, cols, &lines, row, col)?;
            }
            at = (row, col);
            if ring && vi.editor.flag("visualbell") && !vi.editor.value("t_vb").is_empty() {
                console::flash()?;
            }
            ring = false;
            (parts.drawn, parts.stale) = (lines, false);
            parts.title.set(vi.title())?;
            parts.shape.set(&vi.editor)?;
            parts.mouse.set(match vi.takes_mouse() {
                true => vi.editor.value("ttymouse"),
                false => b"",
            })?;
        }
        let mut patience = vi.patience();
        let works = parts.screen.is_some() && !parts.decoder.in_paste();
        let jobs = works && vi.editor.has_jobs();
        let due = vi.due().filter(|_| works);
        if jobs || due.is_some() {
            // What a timer or a program does in between makes no longer mapping of the keys.
            patience = patience.saturating_sub(vi.since_key());
            patience = patience.min(due.unwrap_or(patience));
        }
        // The copy waits for a time without keys, whatever else goes on in it.
        let still = vi.since_key().min(copied.elapsed());
        let pause = vi.editor.copy_waits();
        let pause = pause.map(|pause| pause.saturating_sub(still));
        let pause = pause.filter(|pause| *pause <= patience);
        let asked_at = Instant::now();
        let mut news = false;
        let mut input = match early {
            Some(input) => input,
            None => {
                let time = pause.unwrap_or(patience);
                if jobs {
                    wait_with_jobs(console, parts, vi, time, &mut news)?
                } else {
                    console.input(parts, time, vi.key_patience())?
                }
            }
        };
        let pause = pause.filter(|pause| input == Input::Timeout && asked_at.elapsed() >= *pause);
        if let Some(pause) = pause {
            // Nobody types, so this is the time to get the copy on the disk.
            copied = Instant::now();
            if let Some(e) = vi.editor.settle_copy() {
                vi.say(e);
                continue;
            }
            if !parts.decoder.in_paste() && !news {
                let left = patience.saturating_sub(pause);
                input = match jobs {
                    true => wait_with_jobs(console, parts, vi, left, &mut news)?,
                    false => console.input(parts, left, vi.key_patience())?,
                };
            }
        }
        if input == Input::Timeout && parts.screen.is_some() && !parts.decoder.in_paste() {
            let mut said = Vec::new();
            drop(own);
            bu_lines::begin_work();
            let asked = vi.editor.asked;
            // Programs that always have something to say leave the timers their time, and the
            // keys that wait for longer mappings.
            if news {
                vi.pass_jobs(&mut said);
            }
            let passed = vi.pass_time(&mut said);
            let given_up = news && vi.patience() <= vi.since_key();
            let worked = bu_lines::end_work();
            own = console.parts()?;
            if worked {
                own.tty.raw()?;
            }
            if passed || news {
                unkept = true;
                waited =
                    Some(at).filter(|_| said.is_empty() && !worked && vi.editor.asked == asked);
                if !said.is_empty() {
                    vi.print(&since_redraw(said), own.tty.size().0);
                }
                if !given_up {
                    continue;
                }
            }
        }
        let parts = &mut *own;
        if let Input::Key(Key::Unknown(bytes)) = &input {
            // A report that came late is of a mode without the mouse.
            let taken = parts.screen.is_some() && vi.takes_mouse();
            let key = vi.mouse_key(bytes).filter(|_| taken);
            if let Some(key) = key {
                let clicked = Event::of(&key).map(|event| event.act);
                input = match (&vi.pager, clicked) {
                    (Some(_), Some(Act::Press(Button::Left))) if !vi.editor.picks() => {
                        Input::Key(Key::Byte(b' '))
                    }
                    (Some(_), _) => continue,
                    _ => Input::Key(key),
                };
            }
        }
        // The program in a terminal has a use of its own for Ctrl-Z.
        let input = match input {
            Input::Suspend if vi.has_program() => Input::Key(Key::Byte(26)),
            input => input,
        };
        match input {
            // Its end can be lost, and then all keys are text of it.
            Input::Timeout if parts.decoder.in_paste() => {
                if parts.decoder.lull().is_some_and(|lull| lull.is_zero()) {
                    vi.say(PASTING)
                } else if vi.message == PASTING.as_bytes() {
                    vi.unsay()
                }
            }
            // A report of the mouse or the focus, or a key without a meaning.
            Input::Key(Key::Unknown(bytes)) => {
                if let Some(dark) = console::dark_background(&bytes) {
                    vi.editor.terminal_is_dark(dark);
                }
                continue;
            }
            // A mapping that could have been longer runs without another key.
            input @ (Input::Key(_) | Input::Timeout) => {
                let key = match input {
                    Input::Key(key) => Some(key),
                    _ => None,
                };
                if vi.message == PASTING.as_bytes() {
                    vi.unsay();
                }
                if key.is_none() && vi.matched {
                    // The cursor comes back from the match that it showed.
                    continue;
                }
                if parts.screen.is_none() {
                    // A command that ran in the terminal is done, and so is what it said.
                    parts.resume()?;
                    vi.unsay();
                    vi.returns = key == Some(Key::Byte(b':'));
                    if matches!(
                        key,
                        Some(Key::Enter | Key::Escape | Key::Byte(b' ' | 10 | 3))
                    ) {
                        continue;
                    }
                }
                let (rows, cols) = match vi.pager {
                    Some(_) => parts.tty.size(),
                    None => vi.screen,
                };
                let picks = vi.editor.picks();
                let answers = |pager: &Pager, key: &Key| {
                    picks && pager.is_at_end() && key != &Key::Byte(b':')
                };
                let paged = vi.pager.as_mut().zip(key.as_ref());
                if let Some((pager, key)) = paged.filter(|(pager, key)| !answers(pager, key)) {
                    match pager.key(key, rows) {
                        After::Stay => continue,
                        // Measured: the question comes below what showed.
                        After::Done if picks => {
                            pager.cut();
                            continue;
                        }
                        done => {
                            if key == &Key::Byte(b':') {
                                if let Some(pager) = &vi.pager {
                                    vi.covered = Some(vi.paged(pager, rows, cols));
                                }
                            }
                            vi.pager = None;
                            vi.unsay();
                            if matches!(done, After::Done) {
                                continue;
                            }
                        }
                    }
                }
                if key == Some(Key::Byte(26)) && vi.idle() {
                    // Ctrl-Z reaches the editor as a key.
                    drop(own);
                    stop(vi, console)?;
                    continue;
                }
                drop(own);
                let revision = (vi.editor.buffer.modified(), vi.editor.buffer.revision());
                let mut out = ExOutput {
                    text: Vec::new(),
                    gone: Vec::new(),
                    console,
                };
                console.stays.set(false);
                vi.ended = false;
                bu_lines::begin_work();
                if key.is_some() {
                    vi.touched();
                }
                match key {
                    Some(key) => {
                        #[cfg(test)]
                        crash::at(&key);
                        vi.key(key, &mut out)
                    }
                    None => vi.give_up(&mut out),
                }
                let worked = bu_lines::end_work();
                if std::mem::take(&mut vi.editor.colors.repaint) && vi.message.starts_with(b":") {
                    vi.unsay();
                }
                let covered = console.parts()?.screen.is_none();
                if vi.editor.hushed && out.text.starts_with(bu_lines::REDRAWN) {
                    // What was said before the command that ran there still counts.
                    out.gone.append(&mut out.text);
                    out.text = std::mem::take(&mut out.gone);
                }
                if vi.editor.is_unsure() && (!covered || vi.editor.hushed) {
                    if covered {
                        let mut parts = console.parts()?;
                        parts.tty.raw()?;
                        parts.resume()?;
                    }
                    vi.look_around(&mut out);
                }
                if std::mem::take(&mut vi.editor.stopping) {
                    stop(vi, console)?;
                }
                let mut own = console.parts()?;
                let parts = &mut *own;
                if worked && parts.screen.is_some() {
                    parts.tty.raw()?;
                }
                // What the command said counts more, such as why it did not write the file.
                // With more keys to come, the copy waits for the next screen.
                unkept = skips && !vi.editor.done();
                let kept = if unkept {
                    vi.editor.owe_copy(1);
                    None
                } else {
                    vi.editor.keep_copy(1)
                };
                if let Some(e) = kept.filter(|_| !vi.said) {
                    vi.say(e);
                }
                if vi.redraw || vi.editor.flag("redraw") {
                    if let Some(active) = &mut parts.screen {
                        active.invalidate();
                    }
                    vi.redraw = false;
                }
                if vi.message == bu_lines::FILTER_FAILED.as_bytes() {
                    if let Some(line) = out.text.split(|&b| b == b'\n').find(|s| !s.is_empty()) {
                        vi.message.extend_from_slice(b": ");
                        vi.message.extend_from_slice(line);
                    }
                } else if parts.screen.is_some() && !out.text.is_empty() {
                    let mut text = since_redraw(std::mem::take(&mut out.text));
                    // Measured: after what a script said, nothing says that Ctrl-C ended it.
                    vi.ended = vi.message == b"Interrupted";
                    if std::mem::take(&mut vi.noted) && !vi.editor.table && !vi.ended {
                        text.extend_from_slice(&vi.message);
                    }
                    vi.print(&text, rows);
                    if vi.asking.is_some() {
                        // The keys of a mapping went on to another command below that.
                        if let Some(pager) = vi.pager.take() {
                            vi.covered = Some(vi.paged(&pager, rows, parts.tty.size().1));
                        }
                    }
                }
                let left = std::mem::take(&mut out.text);
                let changed = revision.1 != vi.editor.buffer.revision();
                if !revision.0 && changed && vi.editor.readonly() {
                    let warning = b"W10: Warning: Changing a readonly file";
                    if !vi.said || vi.typed {
                        // The command itself on the message line is no answer.
                        vi.say(warning);
                    } else if vi.noted && vi.cut == edit::Cut::Usual && vi.editor.buffer.modified()
                    {
                        vi.message.splice(0..0, [warning, &b"\n"[..]].concat());
                    }
                }
                vi.fold_message((rows, cols));
                if parts.screen.is_none() && std::mem::take(&mut vi.editor.hushed) {
                    parts.tty.raw()?;
                    parts.resume()?;
                    if !left.is_empty() {
                        vi.print(&since_redraw(left), rows);
                    }
                } else if parts.screen.is_none() {
                    // POSIX vi: leave child output visible until acknowledged.
                    if left != b"!\n" {
                        io::stdout().write_all(&left)?;
                    }
                    io::stdout().write_all(b"\n")?;
                    if vi.editor.is_unsure() {
                        // The question comes below what the command wrote.
                        drop(own);
                        let mut said = Vec::new();
                        vi.look_around(&mut said);
                        for line in said.split_inclusive(|&b| b == b'\n') {
                            io::stdout().write_all(line.trim_ascii_end())?;
                            io::stdout().write_all(b"\r\n")?;
                        }
                        console.parts()?.tty.raw()?;
                    } else {
                        parts.tty.raw()?;
                    }
                    acknowledge()?;
                }
            }
            Input::Signal(SIGINT | SIGQUIT) => {
                // POSIX ex Asynchronous Events. Finish text input like Escape,
                // otherwise alert and abandon the partially entered command.
                parts.tty.raw()?;
                parts.decoder = Decoder::whole_csi();
                if let Some(active) = &mut parts.screen {
                    active.invalidate();
                    // What it interrupted has said so.
                    let ended = std::mem::take(&mut vi.ended) || vi.message == b"Interrupted";
                    if vi.inserting || !ended {
                        ring = !vi.inserting;
                        drop(own);
                        vi.key(Key::Byte(3), &mut io::sink());
                    }
                } else {
                    parts.resume()?;
                }
            }
            Input::Signal(sig) => return Ok(Some(sig)),
            Input::Resize => {
                if let Some(active) = &mut parts.screen {
                    active.invalidate();
                }
            }
            Input::Suspend => {
                drop(own);
                stop(vi, console)?;
            }
            Input::Eof => return Err(io::Error::other("terminal input closed")),
        }
    }
    Ok(None)
}

// bu_opt returns each value as a slice of argv, so a value that is part of a
// longer word was joined to its option letter. Returns that word.
fn joined<'a>(
    args: &'a [std::ffi::OsString],
    value: &std::ffi::OsStr,
) -> Option<&'a std::ffi::OsStr> {
    let value = value.as_bytes();
    args.iter().map(|word| word.as_os_str()).find(|word| {
        let bytes = word.as_bytes();
        bytes.as_ptr_range().contains(&value.as_ptr()) && !std::ptr::eq(bytes, value)
    })
}

fn too_many(diag: &Diagnostics, file: impl AsRef<OsStr>) -> ExitCode {
    let mut reason = b"too many files with -: \"".to_vec();
    reason.extend_from_slice(file.as_ref().as_bytes());
    reason.push(b'"');
    diag.usage_os(OsStr::from_bytes(&reason), 1)
}

// Vim names a script file it cannot open in the quoted form, with status 2.
fn refuse(prefix: &[u8], path: &std::ffi::OsStr) -> ExitCode {
    let mut text = prefix.to_vec();
    text.extend_from_slice(path.as_bytes());
    text.extend_from_slice(b"\"\n");
    let _ = io::stderr().write_all(&text);
    ExitCode::from(2)
}
