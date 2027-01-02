//! The two ways to run: batches of text, and the screen with its keys.
use super::{
    columns::FIELDS,
    keys::Action,
    line::{cells, Line},
    sample::{Frame, History},
    window::MESSAGE,
    Options,
};
use bu_diag::file_error;
use bu_proc::Proc;
use bu_screen::{Decoder, Input, InputMode, Key, Screen, Terminal};
use bu_sys::{
    errno::ESRCH,
    process::{kill, setpriority, Scope},
    signal::{SIGALRM, SIGPIPE, SIGUSR1, SIGUSR2},
};
use std::{
    io::{self, IsTerminal, Write},
    os::fd::AsFd,
    process::ExitCode,
    time::{Duration, Instant},
};

fn batch(p: Proc, mut o: Options) -> io::Result<()> {
    // Text only, though the settings are those of a screen.
    for w in &mut o.windows {
        (w.no_bold, w.color) = (true, false);
    }
    let mut history = History::new(p);
    history.resample(&o, bu_sys::wait_interval)?;
    let mut out = io::stdout().lock();
    let mut count = 0u64;
    loop {
        let frame = history.read(&o)?;
        if count > 0 {
            writeln!(out)?
        }
        // top(1) uses the terminal unless -w overrides it.
        let width = bu_sys::terminal_columns(out.as_fd())
            .filter(|&n| n > 0)
            .unwrap_or(80);
        let (rows, width) = o.dimensions(usize::MAX, width.into());
        for line in frame.lines(&mut o, width).into_iter().take(rows) {
            out.write_all(&line)?;
            writeln!(out)?;
        }
        out.flush()?;
        count += 1;
        if o.frames.map(u64::from) == Some(count) {
            return Ok(());
        }
        if !o.delay.is_zero() {
            bu_sys::wait_interval(o.delay.as_nanos() as u64)?
        }
    }
}

/// How long a message stays, unless a key comes first.
const NOTICE: Duration = Duration::from_secs(2);

fn interactive(p: Proc, mut o: Options) -> io::Result<()> {
    if !io::stdin().is_terminal() {
        return Err(io::Error::other("failed tty get"));
    }
    let mut tty = Terminal::open_in(InputMode::Prompt)?;
    tty.end_on(&[SIGUSR1, SIGUSR2, SIGALRM, SIGPIPE]);
    let redirected = !io::stdout().is_terminal();
    let mut screen = Screen::primary(io::stdout().lock(), false);
    let mut keys = Decoder::whole();
    let mut history = History::new(p);
    history.resample(&o, bu_sys::wait_interval)?;
    let mut count = 0u64;
    let mut message: Option<(Vec<u8>, Instant)> = None;
    loop {
        let frame = history.read(&o)?;
        count += 1;
        let start = Instant::now();
        loop {
            let (rows, columns) = tty.window();
            let (height, width) = o.dimensions(rows, columns);
            let mut view = frame.view(&mut o, height, width);
            let question = o.question();
            // The first row will do where there is no room for the message line.
            let row = view.message.min(height.saturating_sub(1));
            if view.lines.len() <= row {
                view.lines.resize(row + 1, Vec::new());
            }
            let mut column = 0;
            if let Some(question) = &question {
                let mut line = Line::new(width);
                line.put(o.asking(), question);
                // Of a long answer, the end is in view.
                let room = width.saturating_sub(line.used() + 1);
                let mut shown = o.session.line.before_cursor();
                while bu_screen::columns(shown) > room {
                    let first = bu_locale::units(shown).next().map_or(1, |(_, b)| b.len());
                    shown = &shown[first..];
                }
                column = line.used() + bu_screen::columns(shown);
                let after = &o.session.line.line()[o.session.line.before_cursor().len()..];
                line.put(Default::default(), [shown, after].concat());
                view.lines[row] = line.done();
            } else if let Some((text, _)) = &message {
                let mut line = Line::new(width);
                let look = o.reversed(MESSAGE);
                line.put(look, [b" ", text.as_slice(), b" "].concat());
                view.lines[row] = line.done();
            }
            // Cursor moves alone don't separate rows for a pipe or file.
            if redirected {
                for line in &mut view.lines {
                    line.push(b'\n');
                }
            }
            screen.show_cursor(question.is_some())?;
            if question.is_some() {
                let column = column.min(width.saturating_sub(1)) + 1;
                screen.draw_at(height, width, &view.lines, row + 1, column)?;
            } else {
                screen.draw(height, width, &view.lines, false)?;
            }
            if o.frames.map(u64::from) == Some(count) {
                return Ok(());
            }
            let sample = if o.paused() {
                Duration::MAX
            } else {
                o.delay.saturating_sub(start.elapsed())
            };
            let notice = message.as_ref().map_or(Duration::MAX, |(_, since)| {
                NOTICE.saturating_sub(since.elapsed())
            });
            let key = match keys.read(&mut tty, sample.min(notice))? {
                Input::Signal(_) | Input::Eof => return Ok(()),
                Input::Suspend => {
                    screen.suspend(&tty, question.is_some())?;
                    continue;
                }
                Input::Resize => {
                    screen.invalidate();
                    continue;
                }
                Input::Timeout if notice < sample => {
                    message = None;
                    continue;
                }
                Input::Timeout => break,
                Input::Key(Key::Escape) if keys.is_waiting() => {
                    match keys.read(&mut tty, Duration::ZERO)? {
                        Input::Key(key) => with_alt(key),
                        _ => Key::Escape,
                    }
                }
                Input::Key(key) => key,
            };
            message = None;
            let said = match o.key(key, &frame, (height, width)) {
                Action::Draw => continue,
                Action::Quit => return Ok(()),
                Action::Refresh => break,
                Action::Resample => {
                    history.resample(&o, bu_sys::wait_interval)?;
                    break;
                }
                Action::Say(text) => Some(text),
                Action::Save => Some(match o.save(bu_sys::user_ids().1 == 0) {
                    Ok(path) => {
                        let path = path.as_os_str().as_encoded_bytes();
                        [b"Wrote configuration to '", path, b"'"].concat()
                    }
                    Err(e) => format!("Failed to write the configuration, {}", file_error(&e)).into(),
                }),
                Action::Kill(pid, n) => allowed(&o, &frame, pid)
                    .and_then(|_| kill(pid as i32, n))
                    .err()
                    .map(|e| format!("Failed signal pid '{pid}' with '{n}': {}", file_error(&e)).into()),
                Action::Nice(pid, n) => allowed(&o, &frame, pid)
                    .and_then(|_| setpriority(Scope::Process, pid, n))
                    .err()
                    .map(|e| format!("Failed renice of PID {pid} to {n}: {}", file_error(&e)).into()),
                Action::Group(pid, n) => allowed(&o, &frame, pid)
                    .and_then(|_| {
                        // proc_pid_autogroup(5) takes a nice value.
                        let file = frame.source.proc.procfs().join(format!("{pid}/autogroup"));
                        std::fs::OpenOptions::new()
                            .write(true)
                            .open(file)?
                            .write_all(n.to_string().as_bytes())
                    })
                    .err()
                    .map(|e| format!("autogroup open failed, {}", file_error(&e)).into()),
            };
            match said {
                Some(text) => {
                    let (text, _) = cells(&text, width.saturating_sub(2));
                    o.log(&text);
                    message = Some((text, Instant::now()));
                }
                None => break,
            }
        }
    }
}
/// The processes of a copied /proc are not those of this system, and a process that ended
/// while its question was open can have left its number to another.
pub(crate) fn allowed(o: &Options, frame: &Frame, pid: u32) -> io::Result<()> {
    if o.readonly {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let Some(row) = frame.row(pid) else {
        return Ok(());
    };
    match frame.source.proc.stat(pid) {
        Ok(now) if now.field(22) != row.stat.field(22) => Err(io::Error::from_raw_os_error(ESRCH)),
        _ => Ok(()),
    }
}
/// top(1) §4: what Alt and a letter stand for.
fn with_alt(key: Key) -> Key {
    match key {
        Key::Byte(b'h') => Key::Left,
        Key::Byte(b'j') => Key::Down,
        Key::Byte(b'k') => Key::Up,
        Key::Byte(b'l') => Key::Right,
        Key::Backspace | Key::Byte(8) => Key::Home,
        Key::Enter | Key::Byte(10) => Key::PageDown,
        Key::Byte(11) => Key::PageUp,
        Key::Byte(12) => Key::End,
        _ => Key::Escape,
    }
}

const HELP: &str = "Usage: top [-AbcHhiOSsV1] [-d seconds] [-n frames] [-w[columns]]
           [-E kmgtpe] [-e kmgtp] [-o [+|-]field] [-p PID,... | -u user | -U user]
  -A   use built-in defaults alone     -b   print snapshots
  -c   show arguments                  -H   list threads
  -i   hide idle tasks                 -1   split CPU totals by core
  -E   set summary memory units        -e   set task memory units
  -O   list fields                     -o   sort by field
  -S   include reaped child time       -s   block signal, nice and delay changes
  -u   match effective user            -U   match any user ID (! excludes)
  -V   print version                   -h   show help
While it runs, h shows the keys, and q ends it.";

// Breenix generate_cpuinfo on x86 reports the logical index as core id.
// As in lscpu, decode the SMT shift from CPUID (Intel SDM 2A, leaf 0BH).
#[cfg(target_arch = "x86_64")]
fn apic_shift() -> Option<u32> {
    if bu_sys::cpu::cpuid(0, 0).eax < 0x0b {
        return None;
    }
    let r = bu_sys::cpu::cpuid(0x0b, 0);
    ((r.ecx >> 8) & 0xff == 1 && r.ebx & 0xffff != 0).then_some(r.eax & 31)
}

fn list() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for field in &FIELDS {
        writeln!(out, "{}", field.name)?;
    }
    Ok(())
}

pub(crate) fn run(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    // A reader such as head closing the pipe ends top successfully.
    if let Err(e) = bu_sys::ignore_sigpipe() {
        bu_sys::eprintln!("top: {e}");
        return ExitCode::FAILURE;
    }
    let args = argv.skip(1).collect::<Vec<_>>();
    let words = args
        .iter()
        .map(|s| s.as_encoded_bytes())
        .collect::<Vec<_>>();
    let result = Options::startup(&words, bu_sys::user_ids().1 == 0).and_then(|mut o| {
        let snapshots = std::env::var_os("TOP_SNAPSHOTS").map(std::path::PathBuf::from);
        let p = Proc::new(snapshots.as_deref().unwrap_or(std::path::Path::new("/")));
        let output = if o.help {
            writeln!(io::stdout(), "{HELP}")
        } else if o.list {
            list()
        } else if o.version {
            writeln!(
                io::stdout(),
                "{}",
                bu_diag::version_line("top", env!("CARGO_PKG_VERSION"))
            )
        } else {
            if let Some(root) = snapshots {
                o.replay(&root).map_err(|e| e.to_string().into_bytes())?;
            }
            #[cfg(target_arch = "x86_64")]
            if !o.readonly {
                o.smt_shift = apic_shift();
            }
            if o.batch {
                batch(p, o)
            } else {
                interactive(p, o)
            }
        };
        match output {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            result => result.map_err(|e| bu_sys::errno::reason(&e).into_bytes()),
        }
    });
    if let Err(e) = result {
        let _ = io::stderr().write_all(&[b"top: ".as_slice(), &e, b"\n"].concat());
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
