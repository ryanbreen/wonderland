//! hexedit(1). Keep edits in memory until an explicit save.
#![forbid(unsafe_code)]
use bu_screen::{Decoder, Input, InputMode, Key, Prompt, Screen, Terminal};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Write},
    os::fd::AsFd,
    process::ExitCode,
    time::{Duration, Instant},
};

mod editor;
use editor::{Editor, Progress, Search};

/// The bytes that hexadecimal digits stand for, which can have blanks between them.
fn digits(s: &[u8]) -> Result<Vec<u8>, &'static str> {
    let digits: Option<Vec<u32>> = s
        .iter()
        .filter(|&&c| c != b' ')
        .map(|&c| char::from(c).to_digit(16))
        .collect();
    let digits = digits.ok_or("Invalid hexa string")?;
    if !digits.len().is_multiple_of(2) {
        return Err("Must be an even number of chars");
    }
    let pairs = digits.chunks_exact(2);
    Ok(pairs.map(|pair| (pair[0] << 4 | pair[1]) as u8).collect())
}
/// Hexadecimal digits in an offset on this screen, at least eight.
fn offset_digits(last: u64) -> usize {
    ((64 - last.leading_zeros()).div_ceil(4) as usize).max(8)
}
fn lines(ed: &mut Editor, start: u64, rows: usize, width: usize) -> io::Result<Vec<Vec<u8>>> {
    let bytes = ed.bytes(start, rows * width)?;
    let digits = offset_digits(start + (rows * width) as u64 - 1);
    let mut lines = Vec::with_capacity(rows);
    for row in 0..rows {
        let at = row * width;
        let mut line = format!("{:0digits$X}   ", start + at as u64).into_bytes();
        let cells = bytes.get(at..).unwrap_or_default();
        let cells = &cells[..cells.len().min(width)];
        for i in 0..width {
            if i > 0 && i % 4 == 0 {
                line.push(b' ')
            }
            if let Some(b) = cells.get(i) {
                let changed = ed.changed(start + (at + i) as u64);
                if changed {
                    line.extend(b"\x1b[1m")
                }
                line.extend(format!("{b:02X} ").bytes());
                if changed {
                    line.extend(b"\x1b[0m")
                }
            } else {
                line.extend(b"   ")
            }
        }
        line.push(b' ');
        line.extend(
            cells
                .iter()
                .map(|&b| if (32..127).contains(&b) { b } else { b'.' }),
        );
        lines.push(line);
    }
    Ok(lines)
}
/// A position in hexadecimal, with or without 0x.
fn position(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?.trim();
    let digits = text.strip_prefix("0x").or(text.strip_prefix("0X"));
    let digits = digits.unwrap_or(text);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}
enum Dialog {
    Search(bool, bool, Prompt),
    Goto(Prompt),
    Save(bool),
    Notice(&'static str),
    Failed(&'static str, io::Error),
}
/// Search for a moment. Return the search if it has further to go.
fn advance(ed: &mut Editor, mut search: Search) -> (Option<Search>, Option<Dialog>) {
    let start = Instant::now();
    loop {
        match ed.find(&mut search) {
            Ok(Progress::Found) => return (None, None),
            Ok(Progress::Missing) => return (None, Some(Dialog::Notice("not found"))),
            Ok(Progress::Unfinished) if start.elapsed() < Duration::from_millis(100) => (),
            Ok(Progress::Unfinished) => {
                let text = "searching, press any key to stop";
                return (Some(search), Some(Dialog::Notice(text)));
            }
            Err(e) => return (None, Some(Dialog::Failed("Read", e))),
        }
    }
}
/// A search prompt with what was sought the last time.
fn again(sought: &[Vec<u8>; 2], ascii: bool) -> Prompt {
    let mut prompt = Prompt::default();
    for &b in &sought[usize::from(ascii)] {
        prompt.edit(Key::Byte(b));
    }
    prompt
}
const DEVICE_END: &str = "end of device";
/// Change the byte here and move past it, to the same digit.
fn enter(ed: &mut Editor, b: u8) -> io::Result<Option<Dialog>> {
    if !ed.put(b)? {
        return Ok(Some(Dialog::Notice(DEVICE_END)));
    }
    ed.pos += 1;
    Ok(None)
}
/// The columns of a row with so many bytes, for offsets of eight digits.
fn columns(width: usize) -> usize {
    12 + 4 * width + (width - 1) / 4
}
fn session(file: File, path: &[u8], readonly: bool, length: Option<usize>) -> io::Result<()> {
    let name = path.rsplit(|&b| b == b'/').next().unwrap_or(path);
    let mut ed = Editor::new(file)?;
    // The terminal is set back when nobody reads the output any more.
    bu_sys::ignore_sigpipe()?;
    let mut tty = Terminal::open_in(InputMode::Editor)?;
    // hexedit uses raw input and keeps the terminal's erase feedback bit.
    let input = io::stdin();
    let mut attrs = bu_sys::terminal_attributes(input.as_fd())?;
    attrs.c_lflag |= bu_sys::screen::ECHOE;
    bu_sys::set_terminal_attributes(input.as_fd(), bu_sys::terminal::TCSANOW, &attrs)?;
    let mut screen = Screen::new(bu_sys::stdout(), false)?;
    let mut keys = Decoder::default();
    let mut dialog = None;
    let mut quote = false;
    let mut search = None;
    // The last answers to the search prompts for hexadecimal digits and for text.
    let mut sought = [vec![], vec![]];
    // The first byte on the screen.
    let mut base = 0;
    // The cursor and the first byte of what the screen shows. From then on there can be edits,
    // and nothing that the terminal does or that cannot be read ends the command.
    let mut shown = None;
    loop {
        let (mut rows, mut cols) = tty.window();
        if rows < 3 || cols < 20 || rows * cols > 4_194_304 {
            if shown.is_none() {
                return Err(io::Error::other("terminal size out of range"));
            }
            (rows, cols) = (rows.clamp(3, 2048), cols.clamp(20, 2048));
        }
        let size_digits = offset_digits(ed.size().unwrap_or(ed.pos).saturating_sub(1));
        // As many groups of four as fit.
        let room = cols.saturating_sub(size_digits - 8);
        let fits = (1..=cols / 16)
            .map(|n| 4 * n)
            .take_while(|&n| columns(n) <= room);
        let most = fits.last().unwrap_or(1);
        let mut width = length.unwrap_or(most);
        if columns(width) > room && shown.is_some() {
            width = most;
        } else if columns(width) > room {
            let text = "term is too small (width) for selected line length";
            return Err(io::Error::other(text));
        }
        let line = width as u64;
        let page = line * (rows - 1) as u64;
        let here = ed.pos / line * line;
        let before = (ed.pos, base);
        // Move the lines no more than the cursor needs.
        base = (base / line * line)
            .min(here)
            .max((here + line).saturating_sub(page));
        let start = base;
        let mut lines = match lines(&mut ed, start, rows - 1, width) {
            Ok(lines) => lines,
            // Go back to what could be read, and keep the edits.
            Err(e) => match shown {
                Some((pos, first)) if (pos, first) != before => {
                    ed.seek(pos);
                    base = first;
                    search = None;
                    dialog = Some(Dialog::Failed("Read", e));
                    continue;
                }
                Some(_) => {
                    let mut lines = vec![vec![]; rows - 1];
                    lines[0] = format!("Read failed: {}", bu_diag::file_error(&e)).into_bytes();
                    lines
                }
                None => return Err(e),
            },
        };
        shown = Some((ed.pos, base));
        let state = if readonly {
            "-%%"
        } else if !ed.modified() {
            "---"
        } else {
            "-**"
        };
        let mut status = format!("{state}  ").into_bytes();
        status.extend(
            name.iter()
                .copied()
                .filter(|c| !c.is_ascii_control())
                .take(cols.saturating_sub(30).max(8)),
        );
        status.extend(format!("       --0x{:X}", ed.pos).bytes());
        let mut part = 0.0;
        if let Some(size) = ed.size().filter(|&size| size > 0) {
            part = (ed.pos as f64 / size as f64 * 100.0).floor();
            status.extend(format!("/0x{size:X}").bytes());
        }
        status.extend(format!("--{part}%").bytes());
        status.resize(status.len().max(columns(width)), b'-');
        status.truncate(cols);
        lines.push(status);
        let x = (ed.pos % width as u64) as usize;
        let extra = offset_digits(start + page - 1) - 8;
        let mut col = extra
            + if ed.ascii {
                13 + 3 * width + (width - 1) / 4 + x
            } else {
                12 + 3 * x + x / 4 + usize::from(ed.low)
            };
        let mut row = 1 + (ed.pos - start) as usize / width;
        if let Some(d) = &dialog {
            let mut msg = match d {
                Dialog::Search(_, ascii, prompt) => {
                    let mut msg = if *ascii {
                        b"ASCII string to search: ".to_vec()
                    } else {
                        b"Hexa string to search: ".to_vec()
                    };
                    msg.extend(
                        prompt
                            .line()
                            .iter()
                            .copied()
                            .filter(|c| !c.is_ascii_control()),
                    );
                    msg
                }
                Dialog::Save(_) => b"Save changes (Yes/No/Cancel) ?".to_vec(),
                Dialog::Goto(prompt) => {
                    let mut msg = b"New position ? 0x".to_vec();
                    msg.extend(prompt.line().iter().filter(|c| !c.is_ascii_control()));
                    msg
                }
                Dialog::Failed(what, e) => {
                    format!("{what} failed: {}", bu_diag::file_error(&e)).into_bytes()
                }
                Dialog::Notice(s) => s.as_bytes().to_vec(),
            };
            row = rows / 2;
            msg.truncate(cols);
            col = msg.len() + 1;
            lines[row - 1] = msg
        }
        screen.draw_at(rows, cols, &lines, row, col.min(cols))?;
        let wait = Duration::from_secs(if search.is_some() { 0 } else { 3600 });
        let key = match keys.read(&mut tty, wait)? {
            Input::Key(_) if search.take().is_some() => {
                dialog = Some(Dialog::Notice("search stopped"));
                continue;
            }
            Input::Timeout if search.is_some() => {
                (search, dialog) = advance(&mut ed, search.take().unwrap());
                continue;
            }
            Input::Key(k) => k,
            Input::Eof | Input::Signal(_) => break,
            Input::Suspend => {
                screen.suspend(&tty, false)?;
                continue;
            }
            _ => continue,
        };
        if key == Key::Byte(3) && !quote {
            break;
        }
        if let Some(d) = dialog.take() {
            match d {
                Dialog::Search(reverse, mut ascii, mut prompt) => {
                    if key == Key::Escape {
                        continue;
                    }
                    if key == Key::Byte(9) {
                        ascii = !ascii
                    } else if let Some(line) = prompt.edit(key) {
                        let needle = if ascii {
                            Ok(line.clone())
                        } else {
                            digits(&line)
                        };
                        sought[usize::from(ascii)] = line;
                        (search, dialog) = match needle {
                            Ok(needle) if needle.is_empty() => (None, None),
                            Ok(needle) => {
                                let search = ed.search(needle, reverse);
                                advance(&mut ed, search)
                            }
                            Err(message) => (None, Some(Dialog::Notice(message))),
                        };
                        continue;
                    }
                    dialog = Some(Dialog::Search(reverse, ascii, prompt))
                }
                Dialog::Goto(mut prompt) => {
                    if key == Key::Escape {
                        continue;
                    }
                    let Some(line) = prompt.edit(key) else {
                        dialog = Some(Dialog::Goto(prompt));
                        continue;
                    };
                    match position(&line) {
                        Some(n) if n <= ed.size().unwrap_or(i64::MAX as u64) => ed.seek(n),
                        _ => dialog = Some(Dialog::Notice("no such position")),
                    }
                }
                Dialog::Save(quit) => {
                    match key {
                        Key::Byte(b'y' | b'Y') => {
                            if let Err(e) = ed.save() {
                                dialog = Some(Dialog::Failed("Save", e));
                                continue;
                            }
                        }
                        Key::Byte(b'n' | b'N') => (),
                        _ => continue,
                    }
                    if quit {
                        break;
                    }
                    dialog = Some(Dialog::Search(false, ed.ascii, again(&sought, ed.ascii)))
                }
                Dialog::Failed(..) | Dialog::Notice(_) => (),
            }
            continue;
        }
        if quote {
            quote = false;
            if let Some(b) = match key {
                Key::Byte(b) => Some(b),
                Key::Enter => Some(13),
                Key::Escape => Some(27),
                Key::Backspace => Some(127),
                _ => None,
            } {
                dialog = enter(&mut ed, b)?;
            }
            continue;
        }
        match key {
            Key::Function(10) | Key::Byte(24) => {
                if !ed.modified() {
                    break;
                }
                dialog = Some(Dialog::Save(true))
            }
            Key::Function(2) | Key::Byte(23) => {
                if let Err(e) = ed.save() {
                    dialog = Some(Dialog::Failed("Save", e));
                    continue;
                }
            }
            Key::Byte(9 | 20) => ed.ascii = !ed.ascii,
            Key::Byte(19 | 18 | b'/') => {
                dialog = Some(if !ed.modified() {
                    let reverse = key == Key::Byte(18);
                    Dialog::Search(reverse, ed.ascii, again(&sought, ed.ascii))
                } else {
                    Dialog::Save(false)
                })
            }
            Key::Enter => dialog = Some(Dialog::Goto(Prompt::default())),
            Key::Left | Key::Byte(2) => ed.left(),
            Key::Right | Key::Byte(6) => ed.right(),
            Key::Up | Key::Byte(16) => ed.up(width as u64),
            Key::Down | Key::Byte(14) => ed.down(width as u64),
            Key::Home | Key::Byte(1) => ed.seek(ed.pos - x as u64),
            Key::End | Key::Byte(5) => ed.seek(ed.pos - x as u64 + width as u64 - 1),
            // The cursor stays in its place on the screen.
            Key::PageDown => {
                let last = ed.size().map(|n| (n.div_ceil(line) + 1) * line);
                if ed.size().is_none_or(|size| base + page <= size) {
                    let next =
                        last.map_or(base + page, |n| n.saturating_sub(page).min(base + page));
                    ed.page(ed.pos - base + next);
                    base = next;
                }
            }
            Key::PageUp => {
                let next = base.saturating_sub(page);
                ed.page(ed.pos - base + next);
                base = next;
            }
            Key::Byte(b'<') => ed.seek(0),
            Key::Byte(b'>') => ed.seek(ed.size().unwrap_or(ed.pos)),
            Key::Byte(12) => screen.invalidate(),
            Key::Byte(21) => ed.undo_all(),
            Key::Backspace => ed.undo(),
            Key::Byte(_) if readonly => dialog = Some(Dialog::Notice("File is read-only")),
            Key::Byte(17) => quote = true,
            Key::Byte(b) if ed.ascii => dialog = enter(&mut ed, b)?,
            Key::Byte(b) if b.is_ascii_hexdigit() => {
                let n = (b as char).to_digit(16).unwrap() as u8;
                let byte = ed.bytes(ed.pos, 1)?.first().copied().unwrap_or(0);
                if ed.low {
                    dialog = enter(&mut ed, (byte & 240) | n)?;
                    ed.low = dialog.is_some()
                } else if ed.put((byte & 15) | (n << 4))? {
                    ed.low = true
                } else {
                    dialog = Some(Dialog::Notice(DEVICE_END))
                }
            }
            _ => screen.bell(),
        }
    }
    Ok(())
}
fn run(argv: impl Iterator<Item = OsString>) -> io::Result<()> {
    let mut args = argv.skip(1);
    let mut file = args.next();
    let mut length = None;
    while let Some(word) = &file {
        let value = match word.as_encoded_bytes() {
            // As many bytes as fit are in a row in any case.
            b"-m" | b"--maximize" => {
                file = args.next();
                continue;
            }
            b"-l" | b"--linelength" => args.next(),
            [b'-', b'l', digits @ ..] => Some(OsString::from(&*String::from_utf8_lossy(digits))),
            _ => break,
        };
        let value = value.and_then(|v| v.to_str()?.parse().ok());
        length = Some(value.ok_or_else(|| io::Error::other(Usage))?).filter(|&n: &usize| n > 0);
        file = args.next();
    }
    match file.as_deref().map(|s| s.as_encoded_bytes()) {
        Some(b"--help" | b"-h") => {
            writeln!(bu_sys::stdout(), "Usage: hexedit [-m] [-l N] FILE\n-l N shows N bytes in a row, and -m as many as fit, as without an option.\nUse arrows to move, Tab to switch columns, / to search, Enter to go to a position, F2 to write, and Ctrl-X to quit. Ctrl-C discards unsaved edits.")?;
            return Ok(());
        }
        Some(b"--version" | b"-V") => {
            writeln!(
                bu_sys::stdout(),
                "{}",
                bu_diag::version_line("hexedit", env!("CARGO_PKG_VERSION"))
            )?;
            return Ok(());
        }
        Some(b"--") => file = args.next(),
        // The reference's sector and color options are refused with its
        // usage line, like any other option.
        Some([b'-', _, ..]) => return Err(io::Error::other(Usage)),
        _ => (),
    }
    let Some(path) = file else {
        return Err(io::Error::other("expected one file"));
    };
    if args.next().is_some() {
        return Err(io::Error::other(Usage));
    }
    let (f, ro) = match File::options().read(true).write(true).open(&path) {
        Ok(f) => (f, false),
        Err(_) => match File::open(&path) {
            Ok(f) => (f, true),
            Err(e) => return Err(io::Error::other(Unopened(path, e))),
        },
    };
    session(f, path.as_encoded_bytes(), ro, length)
}
const USAGE: &str = "usage: hexedit [-s | --sector] [-m | --maximize] [-l<n> | --linelength <n>] [--color] [-h | --help] filename";
#[derive(Debug)]
struct Usage;
impl std::fmt::Display for Usage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(USAGE)
    }
}
impl std::error::Error for Usage {}
/// A file that could not be opened, named in its own bytes.
#[derive(Debug)]
struct Unopened(OsString, io::Error);
impl std::fmt::Display for Unopened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // main writes the name's bytes before this reason.
        f.write_str(&self.reason())
    }
}
impl std::error::Error for Unopened {}
impl Unopened {
    fn reason(&self) -> String {
        // The reference reports a name that does not exist as "Not a file.".
        if self.1.kind() == io::ErrorKind::NotFound || self.1.raw_os_error() == Some(2) {
            "Not a file.".into()
        } else {
            bu_diag::file_error(&self.1)
        }
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let mut err = bu_sys::messages().lock();
            let inner = e.get_ref();
            let _ = if inner.is_some_and(|i| i.is::<Usage>()) {
                writeln!(err, "{USAGE}")
            } else if let Some(file) = inner.and_then(|i| i.downcast_ref::<Unopened>()) {
                err.write_all(b"hexedit: ")
                    .and_then(|_| err.write_all(file.0.as_encoded_bytes()))
                    .and_then(|_| writeln!(err, ": {}", file.reason()))
            } else {
                writeln!(err, "hexedit: {}", bu_diag::file_error(&e))
            };
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests;
