//! whiptail(1): boxes on the terminal that ask and tell for a shell script.
#![forbid(unsafe_code)]
mod look;
mod options;
mod page;
#[cfg(test)]
mod random;

use bu_boxes::feed::{Feed, Line, Load, News, Report, AT_ONCE};
use bu_boxes::{has_colors, Got, Grid, InputMode, Key, Stage, Wishes};
use look::{Look, Part};
use options::{Kind, Run, Wanted};
use page::{Focus, Page};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::ExitCode,
    time::Duration,
};

const NAME: bu_diag::Diagnostics<'static> = bu_diag::Diagnostics("whiptail");
const CANCEL: u8 = 1;
const ERROR: u8 = 255;

/// Runs whiptail with argv, whose first item is the program name.
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let wanted = match options::read(argv.skip(1)) {
        Ok(Run::Help) => return NAME.report_help(options::HELP, 0),
        Ok(Run::Version) => return NAME.report_version(env!("CARGO_PKG_VERSION"), 0),
        Ok(Run::Box(wanted)) => *wanted,
        Err((message, status)) => {
            let message = bu_boxes::text::visible(message.as_bytes());
            if status == ERROR {
                bu_sys::eprintln!(
                    "whiptail: {message}\nTry 'whiptail --help' for more information."
                );
            } else {
                bu_sys::eprintln!("{message}");
            }
            return ExitCode::from(status);
        }
    };
    match run(wanted) {
        Ok(status) => ExitCode::from(status),
        Err(message) => {
            bu_sys::eprintln!("whiptail: {}", bu_boxes::text::visible(message.as_bytes()));
            ExitCode::from(ERROR)
        }
    }
}

/// How a box ended.
enum End {
    /// Ok, or Yes.
    Done,
    /// Cancel, or No.
    Refused,
    /// Escape, or no terminal is left.
    Left,
    Signal(i32),
}

fn run(mut wanted: Wanted) -> Result<u8, String> {
    let said = |what: &str, e: &io::Error| format!("{what}: {}", bu_diag::file_error(e));
    let mut answers = bu_sys::shell::duplicate_number(wanted.output)
        .map(File::from)
        .map_err(|e| said(&format!("cannot write to descriptor {}", wanted.output), &e))?;
    let (kind, separate, clear) = (wanted.kind, wanted.separate, wanted.clear);
    let text = std::mem::take(&mut wanted.text);
    let name = OsStr::from_bytes(&text);
    let of_file = |e: io::Error| said(&name.to_string_lossy(), &e);
    let mut load = (kind == Kind::File).then(|| Load::new(name.into()));
    // Most files are there at once, and what is wrong with one is told without a box.
    let mut contents = match &mut load {
        Some(load) => load.text(Duration::from_millis(200)).map_err(of_file)?,
        None => Some(text.clone()),
    };
    let mut look = Look::new(has_colors() && std::env::var_os("NEWT_MONO").is_none());
    look.of_environment();

    let screen = io::stdout();
    let out = screen.as_fd().try_clone_to_owned().map(File::from);
    let out = out.map_err(|e| said("standard output", &e))?;
    let wishes = |keys| Wishes {
        keys,
        mouse: false,
        alternate: true,
        free_row: true,
    };
    let needs_keys = !matches!(kind, Kind::Info | Kind::Gauge);
    let opened = match kind {
        Kind::Info => None,
        _ => Some(InputMode::Boxes),
    };
    let stage = out
        .try_clone()
        .and_then(|out| Stage::open(out, &wishes(opened)));
    let mut stage = match stage {
        // What only shows something can do so without a keyboard.
        Err(_) if !needs_keys => out
            .try_clone()
            .and_then(|out| Stage::open(out, &wishes(None))),
        stage => stage,
    }
    .map_err(|e| said("cannot open the terminal", &e))?;
    let mut end = None;
    if let (Some(load), None) = (&mut load, &contents) {
        match rest_of(load, &mut stage, &look).map_err(of_file)? {
            Ok(rest) => contents = Some(rest),
            Err(early) => end = Some(early),
        }
    }
    let mut page = Page::new(wanted, &contents.unwrap_or_default());
    let end = match (end, kind) {
        (Some(end), _) => Ok(end),
        (_, Kind::Info) => show(&mut stage, &mut page, &look).map(|()| End::Done),
        (_, Kind::Gauge) => gauge(&mut stage, &mut page, &look),
        _ => ask(&mut stage, &mut page, &look),
    };
    let end = end.map_err(|e| said("terminal", &e))?;
    match end {
        End::Signal(signal) => {
            stage.close(Some(signal), || ());
            return Ok(ERROR);
        }
        _ => {
            if clear {
                let blank = Grid::new(stage.rows, stage.columns, look.style(Part::Root));
                stage.show(&blank).map_err(|e| said("terminal", &e))?;
            }
            stage.close(None, || ());
        }
    }
    match end {
        End::Done => {}
        End::Refused => return Ok(CANCEL),
        _ => return Ok(ERROR),
    }
    let answer = answer(&page, separate);
    answers
        .write_all(&answer)
        .map_err(|e| said("cannot write the answer", &e))?;
    Ok(0)
}

fn show(stage: &mut Stage, page: &mut Page, look: &Look) -> io::Result<()> {
    page.arrange(stage.rows, stage.columns);
    let mut grid = Grid::new(stage.rows, stage.columns, look.style(Part::Root));
    page.draw(&mut grid, look);
    stage.show(&grid)
}

/// Wait for the rest of a file, unless Escape or a signal ends that.
fn rest_of(load: &mut Load, stage: &mut Stage, look: &Look) -> io::Result<Result<Vec<u8>, End>> {
    let mut is_new = true;
    loop {
        if is_new {
            let blank = Grid::new(stage.rows, stage.columns, look.style(Part::Root));
            stage.show(&blank)?;
        }
        if let Some(text) = load.text(Duration::from_millis(20))? {
            return Ok(Ok(text));
        }
        let got = stage.glance()?;
        is_new = got == Got::Resize;
        match got {
            Got::End(Some(signal)) => return Ok(Err(End::Signal(signal))),
            Got::End(None) | Got::Key(Key::Escape) => return Ok(Err(End::Left)),
            _ => {}
        }
    }
}

fn answer(page: &Page, separate: bool) -> Vec<u8> {
    let mut text = Vec::new();
    match page.kind {
        Kind::Input | Kind::Password => text = page.field.bytes(),
        Kind::Menu => text.extend(page.rows.get(page.selected).map_or(&[][..], |r| &r.tag)),
        Kind::Radiolist => {
            let chosen = page.rows.iter().rfind(|r| r.on);
            text.extend(chosen.map_or(&[][..], |r| &r.tag));
        }
        Kind::Checklist => {
            for row in page.rows.iter().filter(|r| r.on) {
                if separate {
                    text.extend([&row.tag, &b"\n"[..]].concat());
                    continue;
                }
                if !text.is_empty() {
                    text.push(b' ');
                }
                text.extend([b"\"", &row.tag[..], b"\""].concat());
            }
        }
        _ => {}
    }
    text
}

/// A text that is too long for the screen scrolls, and has the keys first.
fn ask_first(page: &mut Page) {
    if page.focus != Focus::Button(1) {
        page.focus = page.order()[0];
    }
}

/// Take keys until a button ends the box.
fn ask(stage: &mut Stage, page: &mut Page, look: &Look) -> io::Result<End> {
    page.arrange(stage.rows, stage.columns);
    ask_first(page);
    let end = loop {
        show(stage, page, look)?;
        match stage.read(Duration::MAX)? {
            Got::Key(Key::Byte(12)) => stage.refresh(),
            Got::Key(key) => {
                if let Some(end) = press(page, key) {
                    break end;
                }
            }
            Got::End(Some(signal)) => return Ok(End::Signal(signal)),
            Got::End(None) => return Ok(End::Left),
            _ => {}
        }
    };
    if page.pressed {
        show(stage, page, look)?;
    }
    Ok(end)
}

/// What a button does.
fn push(page: &mut Page) -> Option<End> {
    page.pressed = true;
    match page.focus {
        Focus::Button(0) => Some(End::Done),
        _ => Some(End::Refused),
    }
}

fn press(page: &mut Page, key: Key) -> Option<End> {
    // The control characters that stand for keys.
    let key = match key {
        Key::Byte(14) => Key::Down,
        Key::Byte(16) => Key::Up,
        Key::Byte(22) => Key::PageDown,
        Key::Modified(key, 1) if *key == Key::Byte(b'\t') => return step(page, false, true),
        key => key,
    };
    match (&key, page.focus) {
        (Key::Escape, _) => return Some(End::Left),
        (Key::Function(12), Focus::Button(_)) if page.kind == Kind::YesNo => return push(page),
        (Key::Function(12), _) => return Some(End::Done),
        (Key::Byte(b'\t'), _) => return step(page, true, true),
        (Key::Enter, Focus::Field | Focus::List) => return Some(End::Done),
        (Key::Enter | Key::Byte(b' '), Focus::Button(_)) => return push(page),
        _ => {}
    }
    let is_taken = match page.focus {
        Focus::Text => scroll(page, &key),
        Focus::Field => edit(page, &key),
        Focus::List => choose(page, &key),
        Focus::Button(_) => false,
    };
    if is_taken {
        return None;
    }
    match key {
        Key::Down | Key::Right => step(page, true, false),
        Key::Up | Key::Left => step(page, false, false),
        Key::PageDown => {
            page.focus = page.order().pop()?;
            None
        }
        Key::PageUp => {
            page.focus = page.order()[0];
            None
        }
        _ => None,
    }
}

/// Give the keys to the next part of the box, or to the one before.
fn step(page: &mut Page, forward: bool, around: bool) -> Option<End> {
    let order = page.order();
    let at = order.iter().position(|&f| f == page.focus).unwrap_or(0);
    let last = order.len() - 1;
    page.focus = order[match (forward, at) {
        (true, at) if at == last => {
            if around {
                0
            } else {
                last
            }
        }
        (true, at) => at + 1,
        (false, 0) => {
            if around {
                last
            } else {
                0
            }
        }
        (false, at) => at - 1,
    }];
    None
}

fn scroll(page: &mut Page, key: &Key) -> bool {
    let rows = page.place.text_rows;
    let top = match key {
        Key::Up => page.top.saturating_sub(1),
        Key::Down => page.top + 1,
        Key::PageUp => page.top.saturating_sub(rows),
        Key::PageDown => page.top + rows,
        _ => return false,
    };
    page.scroll_to(top);
    true
}

fn edit(page: &mut Page, key: &Key) -> bool {
    let field = &mut page.field;
    match key {
        Key::Left | Key::Byte(2) => field.left(),
        Key::Right | Key::Byte(6) => field.right(),
        Key::Home | Key::Byte(1) => field.home(),
        Key::End | Key::Byte(5) => field.end(),
        Key::Backspace => {
            field.backspace();
        }
        Key::Delete | Key::Byte(4) => {
            field.delete();
        }
        Key::Byte(11) => field.cut_end(),
        Key::Byte(21) => field.clear(),
        // What a terminal pastes is one line here.
        Key::Paste(text) => {
            let line: Vec<_> = text.iter().copied().filter(|b| *b >= 32).collect();
            field.insert(&line);
        }
        Key::Byte(byte) if *byte >= 32 => field.type_byte(*byte, usize::MAX),
        _ => return false,
    }
    true
}

fn choose(page: &mut Page, key: &Key) -> bool {
    let Some(last) = page.rows.len().checked_sub(1) else {
        return false;
    };
    let is_menu = page.kind == Kind::Menu;
    let rows = page.place.list_rows;
    let selected = page.selected;
    match key {
        Key::Up => page.selected = selected.saturating_sub(1),
        Key::Down => page.selected = (selected + 1).min(last),
        // Elsewhere, these go to the next part.
        Key::Left if !is_menu => page.selected = selected.saturating_sub(1),
        Key::Right if !is_menu => page.selected = (selected + 1).min(last),
        Key::Left if selected == 0 => {}
        Key::PageDown => {
            page.selected = (selected + rows).min(last);
            if is_menu {
                page.list_top = page.selected.min(page.list_most());
            }
        }
        Key::PageUp => {
            page.selected = match is_menu {
                true => selected.saturating_sub(rows.saturating_sub(1)),
                false => selected.saturating_sub(rows),
            };
            if is_menu {
                page.list_top = page.list_top.saturating_sub(rows.saturating_sub(1));
            }
        }
        Key::Home if is_menu => page.selected = 0,
        Key::End if is_menu => page.selected = last,
        Key::Byte(b' ') if !is_menu => {
            if page.kind == Kind::Radiolist {
                let on = page.rows.iter_mut().rfind(|r| r.on);
                if let Some(row) = on {
                    row.on = false;
                }
                page.rows[selected].on = true;
            } else {
                page.rows[selected].on ^= true;
            }
        }
        Key::Byte(letter) if is_menu && letter.is_ascii_graphic() => {
            let is_next = |i: &usize| {
                let first = page.rows[*i].tag.first();
                first.is_some_and(|b| b.eq_ignore_ascii_case(letter))
            };
            let around = (selected + 1..=last).chain(0..selected);
            if let Some(i) = around.into_iter().find(is_next) {
                page.selected = i;
                page.list_top = i.min(page.list_most());
            }
        }
        _ => return false,
    }
    page.reveal();
    true
}

/// Show how far a job is, until its messages end.
fn gauge(stage: &mut Stage, page: &mut Page, look: &Look) -> io::Result<End> {
    // The terminal itself can be the input too. Then its keys are the messages.
    let typed = io::stdin().is_terminal();
    let lines = (!typed).then(|| Feed::new(io::stdin()));
    let mut messages = Report::default();
    let mut line = Vec::new();
    show(stage, page, look)?;
    page.keep_size();
    loop {
        let mut is_over = false;
        if let Some(lines) = &lines {
            let mut wait = Duration::from_millis(50);
            let mut has_news = false;
            // Only the last of the numbers that wait is worth a frame. A job that never waits
            // leaves time for the signals.
            for _ in 0..AT_ONCE {
                match lines.line(wait) {
                    Line::Is(line) => report(page, messages.take(&line)),
                    Line::NotYet => break,
                    Line::Over => {
                        is_over = true;
                        break;
                    }
                }
                (has_news, wait) = (true, Duration::ZERO);
            }
            if has_news {
                show(stage, page, look)?;
            }
        }
        let time = if typed { Duration::MAX } else { Duration::ZERO };
        match stage.read(time)? {
            Got::End(Some(signal)) => return Ok(End::Signal(signal)),
            _ if is_over => return Ok(End::Done),
            Got::Key(Key::Byte(4)) | Got::End(None) if typed => return Ok(End::Done),
            Got::Key(Key::Enter | Key::Byte(b'\n')) if typed => {
                report(page, messages.take(&std::mem::take(&mut line)));
            }
            Got::Key(Key::Byte(12)) => stage.refresh(),
            Got::Key(Key::Byte(byte)) if typed => {
                line.push(byte);
                continue;
            }
            Got::Resize => {}
            _ => continue,
        }
        show(stage, page, look)?;
    }
}

fn report(page: &mut Page, (percent, text): News) {
    page.percent = percent.unwrap_or(page.percent);
    if let Some(text) = text {
        page.set_text(&text);
    }
}
