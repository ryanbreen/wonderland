//! Byte-oriented editor with character movement and cell-based display.
#![forbid(unsafe_code)]
use bu_bytes::ByteSlice;
use bu_screen::{Decoder, Event, Key, Screen, Terminal};
use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Read, Write},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};
mod buffer;
mod draw;
mod editor;
mod files;
mod keymap;
mod menus;
mod options;
mod para;
mod syntax;
#[cfg(test)]
mod tests;
mod view;
use buffer::Buffer;
use draw::view_geometry;
use editor::{Editor, Outcome};
use options::{config, Config};

/// Where the cursor's line goes in the window at the next drawing.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Aim {
    /// Where it is, scrolling as little as that takes.
    #[default]
    Flow,
    /// The middle, when it is out of the window.
    Reveal,
    Center,
    /// The middle, but with no empty rows after the text that could have some.
    Start,
    Top,
    Bottom,
}
/// What reading the terminal can give.
enum Heard {
    Key(Key),
    Resize,
    Suspend,
    Timeout,
    Gone,
}
/// Read a key; `distinct` keeps apart Control+H and Backspace where they differ.
fn listen(
    decoder: &mut Decoder,
    tty: &mut Terminal,
    distinct: bool,
    timeout: Duration,
) -> io::Result<Heard> {
    loop {
        if let Some(key) = decoder.take_distinct_lf(false) {
            return Ok(Heard::Key(key));
        }
        // The rest of a key's sequence follows its Escape at once.
        let waiting = decoder.is_waiting();
        let wait = if waiting {
            Duration::from_millis(50)
        } else {
            timeout
        };
        let quiet = decoder.quiet();
        match tty.wait(wait.min(quiet))? {
            // The console's own name for Control+H, CSI 104;5u.
            Event::Key(8) if distinct && !waiting => decoder.push(b"\x1b[104;5u"),
            Event::Key(b) => decoder.push(&[b]),
            Event::Timeout if waiting => {
                if let Some(key) = decoder.take_distinct_lf(true) {
                    return Ok(Heard::Key(key));
                }
            }
            Event::Timeout if quiet <= wait => {
                if let Some(key) = decoder.end_paste() {
                    return Ok(Heard::Key(key));
                }
            }
            Event::Timeout => return Ok(Heard::Timeout),
            Event::Resize => return Ok(Heard::Resize),
            Event::Suspend => return Ok(Heard::Suspend),
            Event::Signal(_) | Event::Eof => return Ok(Heard::Gone),
        }
    }
}
/// Flow control in termios(3): c_iflag, on BSDs and elsewhere.
const IXON: u32 = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    0x200
} else {
    0x400
};
/// The terminal in nano's profile: the newline mapping is off as well as
/// OPOST, and flow control stays on with -p. The reference leaves OPOST on when
/// standard input is not the terminal.
fn open_terminal(o: &Config) -> io::Result<Terminal> {
    use std::os::fd::AsFd;
    let screen = io::stdout();
    let tty = bu_sys::isatty(screen.as_fd());
    let before = tty
        .then(|| bu_sys::terminal_attributes(screen.as_fd()))
        .transpose()?;
    let terminal = Terminal::open().map_err(|e| match io::stdin().is_terminal() {
        true => e,
        false => io::Error::other("Standard input is not a terminal"),
    })?;
    if let Some(before) = before {
        let mut raw = bu_sys::terminal_attributes(screen.as_fd())?;
        raw.c_oflag &= !bu_sys::screen::ONLCR;
        if !bu_sys::isatty(io::stdin().as_fd()) {
            raw.c_oflag |= bu_sys::screen::OPOST;
        }

        if o.preserve {
            raw.c_iflag |= before.c_iflag & IXON;
        }
        bu_sys::set_terminal_attributes(screen.as_fd(), bu_sys::terminal::TCSANOW, &raw)?;
    }
    Ok(terminal)
}
/// Turn OPOST on, as the reference does when it waits for a key after a program
/// or a search.
fn post_process() -> io::Result<()> {
    use std::os::fd::AsFd;
    let screen = io::stdout();
    if bu_sys::isatty(screen.as_fd()) {
        let mut raw = bu_sys::terminal_attributes(screen.as_fd())?;
        raw.c_oflag |= bu_sys::screen::OPOST;
        bu_sys::set_terminal_attributes(screen.as_fd(), bu_sys::terminal::TCSANOW, &raw)?;
    }
    Ok(())
}
/// Terminal modes that this program turns on and off itself.
#[derive(Default)]
struct Modes {
    mouse: bool,
    hidden: bool,
}
impl Modes {
    /// DECSET 1000 and 1006 report the mouse; 25 shows the cursor.
    fn set(&mut self, mouse: bool, hidden: bool) -> io::Result<()> {
        let mut out = io::stdout();
        if mouse != self.mouse {
            self.mouse = mouse;
            out.write_all(if mouse {
                b"\x1b[?1006;1000h"
            } else {
                b"\x1b[?1006;1000l"
            })?;
        }
        if hidden != self.hidden {
            self.hidden = hidden;
            out.write_all(if hidden { b"\x1b[?25l" } else { b"\x1b[?25h" })?;
        }
        out.flush()
    }
}
/// Run a program on a file that holds the text, and read the file back;
/// `None` when the program fails. A lost connection ends the wait with an error.
fn run_program(words: &[u8], text: &[u8], tty: &Terminal) -> io::Result<Option<Vec<u8>>> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut words = words
        .split(u8::is_ascii_whitespace)
        .filter(|w| !w.is_empty())
        .map(OsStr::from_bytes);
    let program = words.next().ok_or(io::ErrorKind::NotFound)?;
    let path = env::temp_dir().join(format!("nano.{}", std::process::id()));
    let mut file = fs::File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    let result = file.write_all(text).and_then(|()| {
        let mut run = std::process::Command::new(program);
        run.args(words).arg(&path);
        let status = attended(move || run.status(), || tty.hung_up())?;
        if !status.success() {
            return Ok(None);
        }
        fs::read(&path).map(Some)
    });
    let _ = fs::remove_file(&path);
    result
}
/// Do work that waits for another program, but no longer than until `stop`: a program that is
/// still at it must not keep the text from being saved.
fn attended<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
    stop: impl Fn() -> bool,
) -> io::Result<T> {
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(work());
    });
    while !stop() {
        match result.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    Err(gone())
}
fn run(
    argv: impl Iterator<Item = OsString>,
    restricted: bool,
    version: &str,
) -> io::Result<ExitCode> {
    let args = argv.skip(1).collect::<Vec<_>>();
    let Some((o, buffers)) = config(&args, restricted, version)? else {
        return Ok(ExitCode::SUCCESS);
    };
    let mut editor = Editor::new(o, buffers);
    // The terminal holds its signals until the text is safe: a shell that ends sends a second
    // SIGHUP while the first one is being served.
    let mut held = None;
    let result = edit(&mut editor, &mut held);
    let stored = editor.history.store();
    let Err(e) = result else {
        return stored.map(|()| ExitCode::SUCCESS);
    };
    let said = recover(&editor, &env::temp_dir());
    editor.bufs.clear();
    drop(held);
    let mut err = io::stderr().lock();
    let _ = complain(&mut err, &e).and_then(|()| err.write_all(&said));
    Ok(ExitCode::FAILURE)
}
/// Keep the text of each changed buffer, the shown one first, and say where. One that cannot be
/// kept does not stop the others.
fn recover(editor: &Editor, temporary: &Path) -> Vec<u8> {
    let (before, from) = editor.bufs.split_at(editor.at);
    from.iter()
        .chain(before)
        .filter(|b| b.dirty())
        .flat_map(|b| b.recover(&editor.o, temporary))
        .collect()
}
/// Show the editor and give it keys until it quits. The terminal stays open in `held` after a
/// failure.
fn edit(editor: &mut Editor, held: &mut Option<Terminal>) -> io::Result<()> {
    // Text that is not saved is kept when nobody reads the output any more.
    bu_sys::ignore_sigpipe()?;
    editor.take_locks();
    let distinct = editor.o.modern || editor.o.keys.names(keymap::Code::Control(8));
    loop {
        let tty = held.insert(open_terminal(&editor.o)?);
        // The terminal takes this signal too, and a speller that stops reading does not end nano.
        bu_sys::ignore_sigpipe()?;
        let mut decoder = Decoder::whole();
        // Not the output that lets a reader go without a word: what is not saved is kept then.
        let mut screen = Screen::new(io::stdout(), false)?;
        screen.bracketed_paste(true)?;
        let mut modes = Modes::default();
        // A program to run, or a stop.
        let away = loop {
            // The terminal gets this mode before the text that says that a program or a search is
            // done: who waits for the text may look at the mode, or type, at once.
            let mut early = None;
            if std::mem::take(&mut editor.o.post) {
                match listen(&mut decoder, tty, distinct, Duration::ZERO)? {
                    Heard::Timeout => post_process()?,
                    typed => early = Some(typed),
                }
            }
            let (rows, cols) = tty.window();
            if std::mem::take(&mut editor.redraw) {
                screen.invalidate()
            }
            if cols >= 4 {
                let page = editor.viewer.is_some() || editor.browser.is_some();
                let hidden = match editor.ask {
                    Some(editor::Ask::Each(..)) => true,
                    Some(_) => false,
                    None => page && !editor.o.show_cursor || editor.spot.is_some(),
                };
                modes.set(editor.o.mouse && !editor.o.raw_keys, hidden)?;
                let (lines, (row, col)) = draw::draw(editor, (rows, cols));
                screen.draw_at(rows, cols, &lines, row + 1, col + 1)?;
                if std::mem::take(&mut editor.bell) {
                    let mut out = io::stdout();
                    out.write_all(b"\x07").and_then(|()| out.flush())?;
                }
            } else {
                screen.invalidate();
            }
            if let Some(pause) = editor.pause.take() {
                // Keys wait for what comes next.
                std::thread::sleep(pause);
                editor.go_on();
                continue;
            }
            let timeout = editor.fades().unwrap_or(Duration::from_secs(3600));
            let next = match early {
                Some(typed) => typed,
                None => listen(&mut decoder, tty, distinct, timeout)?,
            };
            let next = match next {
                Heard::Key(k) => editor.key(k),
                Heard::Resize => {
                    screen.invalidate();
                    editor.resized();
                    Outcome::Key
                }
                Heard::Suspend => Outcome::Suspend,
                Heard::Timeout => {
                    editor.faded();
                    Outcome::Key
                }
                Heard::Gone => return Err(gone()),
            };
            match next {
                Outcome::Key => (),
                Outcome::Quit => {
                    modes.set(false, false)?;
                    drop(screen);
                    *held = None;
                    return Ok(());
                }
                Outcome::Suspend if editor.o.restricted => (),
                Outcome::Suspend => {
                    modes.set(false, false)?;
                    break None;
                }
                Outcome::Program { words, spell } => {
                    modes.set(false, false)?;
                    break Some((words, spell));
                }
            }
        };
        drop(screen);
        let Some((words, spell)) = away else {
            tty.restore()?;
            let mut out = io::stdout();
            writeln!(out, "\n\nUse \"fg\" to return to nano.").and_then(|()| out.flush())?;
            // The signals stay in hand: a shell that ends must not take the text with it.
            tty.suspend()?;
            if tty.stopping() {
                return Err(gone());
            }
            *held = None;
            editor.status = None;
            continue;
        };
        // A lost connection must not take the texts with it.
        tty.lend()?;
        let result = run_program(&words, &editor.program_text(), tty);
        if tty.hung_up() {
            return Err(gone());
        }
        *held = None;
        editor.o.post = true;
        let name = words
            .split(u8::is_ascii_whitespace)
            .next()
            .unwrap_or_default();
        editor.program_done(name, spell, result);
    }
}
fn gone() -> io::Error {
    options::complain("Received SIGHUP or SIGTERM", b"", "")
}
/// Run nano, or rnano when `restricted`; `version` is the command's own.
pub fn entry(argv: impl Iterator<Item = OsString>, restricted: bool, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    run(argv, restricted, version).unwrap_or_else(|e| {
        let _ = complain(&mut io::stderr().lock(), &e);
        ExitCode::FAILURE
    })
}
fn complain(err: &mut impl Write, e: &io::Error) -> io::Result<()> {
    match e
        .get_ref()
        .and_then(|e| e.downcast_ref::<options::Complaint>())
    {
        // The reference shows a bad value in its own bytes, which can change the terminal.
        Some(c) => err
            .write_all(
                &[
                    c.before.as_bytes(),
                    &view::visible(&c.value),
                    c.after.as_bytes(),
                ]
                .concat(),
            )
            .and_then(|_| writeln!(err)),
        None => writeln!(err, "nano: {}", bu_diag::file_error(e)),
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    entry(
        argv,
        env::args_os()
            .next()
            .and_then(|p| {
                PathBuf::from(p)
                    .file_name()
                    .map(|n| n.as_bytes().starts_with(b"r"))
            })
            .unwrap_or(false),
        env!("CARGO_PKG_VERSION"),
    )
}
