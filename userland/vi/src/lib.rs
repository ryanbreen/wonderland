//! POSIX.1-2024 vi and ex. view starts vi with the readonly option set.
//! Vim reference manual visual.txt and undo.txt define the extensions.
#![forbid(unsafe_code)]
mod cindent;
mod complete;
mod count;
mod digraph;
mod display;
mod edit;
mod format;
mod insert;
mod layout;
mod line_window;
mod motion;
mod notice;
mod object;
mod operate;
mod pager;
mod places;
mod prompt;
mod reindent;
mod rows;
#[cfg(test)]
mod tests;
mod typing;
mod windows;
use bu_diag::Diagnostics;
use bu_lines::{Editor, Options};
use bu_opt::{Arg, OptionValue, Spec};
use bu_screen::{Decoder, Event, Input, InputMode, Key, Screen, Terminal};
use bu_sys::signal::{SIGINT, SIGQUIT};
use edit::Visual;
use pager::After;
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::Duration,
};
use windows::Opening;

const HELP: &str = "Use i to type, Escape to finish, :w to save and :q to quit.
In ex, enter line commands or type visual to start screen editing.
view starts read-only. Use :w! for an explicit write.
  -o[N]        open N windows, or one for each file, one above the other
               (vi, view)
  -O[N]        the same, side by side (vi, view)
  -p[N]        the same, each on a tab page (vi, view)
  -c COMMAND   run COMMAND once the first file is open
  +COMMAND     the same; +LINE goes to that line
  -S FILE      run the commands in FILE once the first file is open
  -r           recover saved edits, or list available recovery files
  -t TAG       open the definition named by TAG
  -R           require an explicit override to write the current file
  -s           suppress prompts and notices (ex)
  -s SCRIPT    read typed keys from SCRIPT first (vi, view)
  -u FILE      read FILE at the start and no other startup file; NONE reads none
  -v           start in screen mode (ex)
  -w ROWS      set the scrolling window
  -w FILE      append typed keys to FILE
  -W FILE      write typed keys to FILE
  --help       show this guide
  --version    identify this build
";
// Vim reads -s as a script of typed keys in screen mode and as silent mode in ex.
macro_rules! options {
    ($s:expr, $($more:tt)*) => {
        &[
            Spec::short_only("readonly", 'R'),
            $s,
            Spec::short_value("scriptout", 'W'),
            Spec::short_value("startup", 'u'),
            Spec::new("", Some('c'), Arg::Required),
            Spec::short_value("source", 'S'),
            // Vim has no long spelling for -w.
            Spec::short_value("window", 'w'),
            Spec::short_only("visual", 'v'),
            Spec::short_only("recover", 'r'),
            Spec::new("tag", Some('t'), Arg::Required),
            Spec::new("help", None, Arg::Flag),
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
    let mut visual = name != "ex";
    let mut silent = false;
    let mut recover = false;
    let mut tag = None;
    let mut keys = Vec::new();
    let mut record = None;
    let args: Vec<_> = argv.skip(1).collect();
    let table = if name == "ex" { EX_OPTIONS } else { VI_OPTIONS };
    let (options, files) = match words(table, &args) {
        Ok(words) => words,
        Err(err) => return diag.usage_os(&err, 1),
    };
    let mut opts = Options {
        version,
        ex: true,
        readonly: name == "view",
        ..Default::default()
    };
    let mut initial = Vec::new();
    let mut windows = None;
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
                let flags = if name == "ex" {
                    "[-s|-v] "
                } else {
                    "[-s SCRIPT] [-o[N]|-O[N]|-p[N]] "
                };
                return diag.help(
                    &format!("Usage: {name} [-rR] {flags}[-c COMMAND] [-t TAG] [-u FILE] [-w ROWS|-w FILE] [-W FILE] [FILE ...]\n{HELP}"),
                    0,
                );
            }
            "version" => return diag.version(version, 0),
            "readonly" => opts.readonly = true,
            "silent" => silent = true,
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
            "visual" if name == "ex" => visual = true,
            "visual" => return diag.error("-v is an ex option", 1),
            "recover" => recover = true,
            "tag" if tag.is_none() => tag = opt.value,
            "tag" => return diag.error("Only one -t tag is allowed", 1),
            _ => unreachable!(),
        }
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
    let mut editor = Editor::new(opts);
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
    if let Err(e) = editor.initialize(visual, &mut io::stdout()) {
        return diag.error(e, 1);
    }
    if list {
        // A startup file can name the folders of the copies.
        return match editor.list_recovery(&mut io::stdout()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => diag.error(e, 1),
        };
    }
    if editor.done() {
        return ExitCode::SUCCESS;
    }
    let warning = editor.take_note();
    // A file starts at its first line on the screen, and at its last one without it.
    editor.ask = visual;
    if let Some(tag) = tag {
        // This comes first, because without it the first file of the list is opened next.
        if let Err(e) = editor.go_to_tag(tag.as_bytes(), 1, false, &mut io::sink()) {
            return diag.error(e, 1);
        }
    }
    editor.arguments(
        files.iter().map(|s| s.as_bytes().to_vec()).collect(),
        recover,
    );
    if let Some(file) = files.first().filter(|_| tag.is_none()) {
        let result = if recover {
            editor.recover(file.as_bytes(), true)
        } else {
            editor.open(file.as_bytes(), &mut io::sink())
        };
        if let Err(e) = result {
            return diag.operand(file, e);
        }
    }
    if script {
        editor.typist = Some(Box::new(Visual::typist()));
        return editor.session(None, &initial).into();
    }
    if files.len() > 1 {
        if let Err(e) = writeln!(io::stdout(), "{} files to edit", files.len()) {
            return diag.error(bu_diag::write_error(&e), 1);
        }
    }
    let mut vi = Visual::new(editor);
    let mut note = vi.editor.take_note();
    if let Some((how, count)) = windows {
        let files: Vec<_> = files.iter().map(|s| s.as_bytes().to_vec()).collect();
        if let Err(e) = vi.open_windows(how, count, &files) {
            note = String::from_utf8_lossy(&vi.editor.explain(e)).into();
        } else if !matches!(how, Opening::Pages) && !vi.message.is_empty() {
            note = String::from_utf8_lossy(&vi.message).into();
        }
    }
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
    if visual {
        vi.begin_session(
            note.into_bytes(),
            std::mem::take(&mut initial),
            tag.is_none(),
        );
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
                return status.into();
            }
            vi.editor.ask = true;
            vi.sync();
        }
        let result = screen(&mut vi, &mut keys, record.as_ref());
        if !matches!(result, Ok(None)) && vi.editor.any_modified() {
            if let Err(e) = vi.editor.preserve_all() {
                let _ = writeln!(io::stderr(), "{e}");
            }
        }
        match result {
            Ok(Some(sig)) => {
                vi.editor.unmark();
                // Both RAII guards have restored the tty and signal actions.
                let _ = io::stderr().write_all(b"\r\n");
                if let Err(e) = bu_sys::process::kill(std::process::id() as i32, sig) {
                    return diag.error(e, 1);
                }
                return ExitCode::FAILURE;
            }
            Ok(None) => visual = false,
            Err(e) => return diag.error(e, 1),
        }
    }
    u8::from(vi.notices.refused).into()
}

// bu-lines flushes ex output before starting a shell, including read and
// write pipes. Drop the alternate screen at that boundary and retain the
// signal handlers while the child uses the original terminal settings.
type Display = Screen<io::BufWriter<io::StdoutLock<'static>>>;
struct ExOutput<'a> {
    text: Vec<u8>,
    screen: &'a mut Option<Display>,
    tty: &'a Terminal,
}

impl Write for ExOutput<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.text.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        if self.screen.take().is_some() {
            self.tty.restore()?;
            let mut stdout = io::stdout().lock();
            stdout.write_all(b"\r\n")?;
            stdout.write_all(&std::mem::take(&mut self.text))?;
            stdout.flush()?;
        }
        Ok(())
    }
}

/// What Vim asks for after output that covers the text.
const CONTINUE: &str = "Press ENTER or type command to continue";

fn enter() -> io::Result<Display> {
    let mut screen = Screen::new(io::BufWriter::new(io::stdout().lock()), false)?;
    screen.bracketed_paste(true)?;
    Ok(screen)
}

fn acknowledge() -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(CONTINUE.as_bytes())?;
    stdout.flush()
}

fn resume() -> io::Result<Display> {
    // The primary screen remembers its cursor across alternate-screen visits.
    io::stdout().write_all(b"\r\n")?;
    enter()
}

fn screen(
    vi: &mut Visual,
    keys: &mut Vec<u8>,
    record: Option<&std::fs::File>,
) -> io::Result<Option<i32>> {
    let mut tty = Terminal::open_in(InputMode::Editor)?;
    let mut screen = Some(enter()?);
    let mut decoder = Decoder::default();
    // Keys read from a -s script come before the terminal's.
    if !keys.is_empty() {
        decoder.push(&std::mem::take(keys));
    }
    let mut previous = Vec::<Vec<u8>>::new();
    vi.line_mode = false;
    // What ex opened has a question only now.
    vi.meet(Some(vi.origin_of_command()));
    vi.editor.keep_copy();
    while !vi.editor.done() && !vi.line_mode {
        // What the commands of the command line said.
        let unseen = std::mem::take(&mut vi.unseen);
        if !unseen.is_empty() {
            vi.print(&unseen, tty.size().0);
        }
        if let Some(active) = &mut screen {
            let (rows, cols) = tty.size();
            bu_lines::begin_work();
            let (mut lines, row, col) = vi.frame(rows, cols);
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
            if std::mem::take(&mut vi.alert) {
                active.bell();
            }
            if bu_lines::end_work() {
                tty.raw()?;
            }
            active.draw_at(rows, cols, &lines, row, col)?;
        }
        match read_input(&mut decoder, &mut tty, record, vi.patience())? {
            // A mapping that could have been longer runs without another key.
            input @ (Input::Key(_) | Input::Timeout) => {
                let key = match input {
                    Input::Key(key) => Some(key),
                    _ => None,
                };
                if screen.is_none() {
                    // A command that ran in the terminal is done, and so is what it said.
                    screen = Some(resume()?);
                    vi.unsay();
                    // A question that nobody has seen yet takes no key.
                    if vi.notices.asks()
                        || matches!(
                            key,
                            Some(Key::Enter | Key::Escape | Key::Byte(b' ' | 10 | 3))
                        )
                    {
                        continue;
                    }
                }
                if let Some((pager, key)) = vi.pager.as_mut().zip(key.as_ref()) {
                    match pager.key(key, tty.size().0) {
                        After::Stay => continue,
                        done => {
                            if key == &Key::Byte(b':') && !vi.notices.asks() {
                                let (rows, cols) = tty.size();
                                vi.covered = Some(pager.screen(&vi.drawn, rows, cols));
                            }
                            vi.pager = None;
                            vi.unsay();
                            if matches!(done, After::Done) || vi.notices.asks() {
                                continue;
                            }
                        }
                    }
                }
                if key == Some(Key::Byte(26)) && vi.idle() {
                    // Ctrl-Z reaches the editor as a key.
                    if let Some(active) = &mut screen {
                        active.suspend(&tty, true)?;
                    }
                    continue;
                }
                let revision = (vi.editor.buffer.modified(), vi.editor.buffer.revision());
                let mut out = ExOutput {
                    text: Vec::new(),
                    screen: &mut screen,
                    tty: &tty,
                };
                bu_lines::begin_work();
                let from = vi.origin_of_command();
                match key {
                    Some(key) => vi.key(key, &mut out),
                    None => vi.give_up(&mut out),
                }
                if bu_lines::end_work() && out.screen.is_some() {
                    tty.raw()?;
                }
                vi.meet(Some(from));
                // What the command said counts more, such as why it did not write the file.
                if let Some(e) = vi.editor.keep_copy().filter(|_| !vi.said) {
                    vi.say(e);
                }
                if vi.redraw || vi.editor.flag("redraw") {
                    if let Some(active) = &mut out.screen {
                        active.invalidate();
                    }
                    vi.redraw = false;
                }
                if vi.message == bu_lines::FILTER_FAILED.as_bytes() {
                    if let Some(line) = out.text.split(|&b| b == b'\n').find(|s| !s.is_empty()) {
                        vi.message.extend_from_slice(b": ");
                        vi.message.extend_from_slice(line);
                    }
                } else if out.screen.is_some() && !out.text.is_empty() {
                    let mut text = std::mem::take(&mut out.text);
                    if std::mem::take(&mut vi.noted) && !vi.editor.table {
                        text.extend_from_slice(&vi.message);
                    }
                    vi.print(&text, tty.size().0);
                }
                let left = std::mem::take(&mut out.text);
                vi.fold_message(tty.size());
                let changed = revision.1 != vi.editor.buffer.revision();
                if !revision.0 && changed && !vi.said && vi.editor.readonly() {
                    vi.say("W10: Warning: Changing a readonly file");
                }
                if screen.is_none() {
                    // POSIX vi: leave child output visible until acknowledged.
                    if left != b"!\n" {
                        io::stdout().write_all(&left)?;
                    }
                    io::stdout().write_all(b"\n")?;
                    tty.raw()?;
                    acknowledge()?;
                }
            }
            Input::Signal(SIGINT | SIGQUIT) => {
                // POSIX ex Asynchronous Events. Finish text input like Escape,
                // otherwise alert and abandon the partially entered command.
                tty.raw()?;
                decoder = Decoder::default();
                if let Some(active) = &mut screen {
                    active.invalidate();
                    // What it interrupted has said so.
                    if vi.inserting || vi.message != b"Interrupted" {
                        if !vi.inserting {
                            active.bell();
                        }
                        vi.key(Key::Byte(3), &mut io::sink());
                    }
                } else {
                    screen = Some(resume()?);
                }
            }
            Input::Signal(sig) => return Ok(Some(sig)),
            Input::Resize => {
                if let Some(active) = &mut screen {
                    active.invalidate();
                }
            }
            Input::Suspend => match &mut screen {
                Some(active) => active.suspend(&tty, true)?,
                None => tty.suspend()?,
            },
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

// Vim names a script file it cannot open in the quoted form, with status 2.
fn refuse(prefix: &[u8], path: &std::ffi::OsStr) -> ExitCode {
    let mut text = prefix.to_vec();
    text.extend_from_slice(path.as_bytes());
    text.extend_from_slice(b"\"\n");
    let _ = io::stderr().write_all(&text);
    ExitCode::from(2)
}

// With -w FILE or -W FILE, each byte read from the terminal is also written
// to the script output before it is decoded. The 50 ms Escape wait matches
// Decoder::read.
fn read_input(
    decoder: &mut Decoder,
    tty: &mut Terminal,
    record: Option<&std::fs::File>,
    limit: Duration,
) -> io::Result<Input> {
    let Some(mut file) = record else {
        return decoder.read_distinct_lf(tty, limit);
    };
    let mut expired = false;
    loop {
        if let Some(key) = decoder.take_distinct_lf(expired) {
            return Ok(Input::Key(key));
        }
        let wait = if decoder.is_waiting() {
            Duration::from_millis(50)
        } else {
            limit
        };
        match tty.wait(wait)? {
            Event::Key(b) => {
                file.write_all(&[b])?;
                decoder.push(&[b]);
                expired = false;
            }
            Event::Timeout if !decoder.is_waiting() => return Ok(Input::Timeout),
            Event::Timeout => expired = true,
            Event::Resize => return Ok(Input::Resize),
            Event::Suspend => return Ok(Input::Suspend),
            Event::Signal(n) => return Ok(Input::Signal(n)),
            Event::Eof => {
                return Ok(decoder
                    .take_distinct_lf(true)
                    .map_or(Input::Eof, Input::Key))
            }
        }
    }
}
