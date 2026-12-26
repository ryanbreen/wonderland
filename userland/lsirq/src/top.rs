//! The repeated tables of irqtop(1).
use super::{delay, Choice, Failure, Key, Reading};
use bu_opt::Parsed;
use bu_screen::{Event, InputMode, Screen, Terminal};
use bu_sys::{handlers::guard, screen, shell, signal::*};
use bu_table::Format;
use std::{
    io::{self, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Processors {
    /// Unless the terminal is too narrow for all of them.
    Auto,
    Always,
    Never,
}

pub(super) struct Page<'a> {
    pub choice: &'a Choice,
    pub processors: Processors,
    /// The host and the time.
    pub title: String,
    /// The width of the terminal.
    pub width: Option<usize>,
}

/// As much of a line as fits in so many cells.
fn cut(line: &[u8], cells: usize) -> Vec<u8> {
    if bu_table::width(line) <= cells {
        return line.to_vec();
    }
    let mut kept = String::new();
    let mut taken = 0;
    for c in String::from_utf8_lossy(line).chars() {
        taken += bu_table::width(c.encode_utf8(&mut [0; 4]).as_bytes());
        if taken > cells {
            break;
        }
        kept.push(c);
    }
    kept.into()
}

impl Page<'_> {
    /// The lines of one page, and which of them holds the names of the columns.
    pub fn lines(&self, now: &Reading, format: Format) -> io::Result<(Vec<Vec<u8>>, Option<usize>)> {
        let total: u64 = now.rows.iter().fold(0, |sum, row| sum.wrapping_add(row.total));
        let delta: u64 = now.rows.iter().fold(0, |sum, row| sum.wrapping_add(row.delta));
        let mut lines = vec![format!("irqtop | total: {total} delta: {delta} | {}", self.title).into_bytes(), Vec::new()];
        let mut text = Vec::new();
        now.table(&self.choice.keys, self.choice.threshold).print(&mut text, format, true)?;
        let mut table: Vec<Vec<u8>> = text.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
        table.pop();
        if format == Format::Json {
            lines.extend(table);
            lines.extend([Vec::new(), Vec::new()]);
            return Ok((lines, None));
        }
        let fit = |line: Vec<u8>| self.width.map_or(line.clone(), |cells| cut(&line, cells));
        let processors = self.processors(now);
        if !processors.is_empty() {
            lines.extend(processors.into_iter().map(fit));
            lines.push(Vec::new());
        }
        if table.is_empty() {
            return Ok((lines, None));
        }
        let widest = table.iter().map(|line| bu_table::width(line)).max().unwrap_or(0);
        let heading = lines.len();
        for mut line in table {
            line.extend(vec![b' '; widest - bu_table::width(&line)]);
            lines.push(fit(line));
        }
        lines.push(Vec::new());
        Ok((lines, Some(heading)))
    }

    /// What part of all interrupts, and of those since the last reading, each processor took.
    fn processors(&self, now: &Reading) -> Vec<Vec<u8>> {
        if self.processors == Processors::Never {
            return Vec::new();
        }
        let share = |part: f64, all: f64| if all == 0. { String::new() } else { format!("{:.1}", part * 100. / all) };
        let all = now.cpus.iter().map(|cpu| cpu.total as f64).sum();
        let new = now.cpus.iter().map(|cpu| cpu.delta as f64).sum();
        let mut lines = [" ".repeat(7), "  %irq:".into(), "%delta:".into()];
        for (at, cpu) in now.cpus.iter().enumerate() {
            let cells = [format!("cpu{}", cpu.number), share(cpu.total as f64, all), share(cpu.delta as f64, new)];
            let width = cells.iter().map(String::len).max().unwrap_or(0);
            for (line, cell) in lines.iter_mut().zip(cells) {
                let width = if cell.is_empty() && at + 1 == now.cpus.len() { 0 } else { width };
                *line += &format!(" {cell:>width$}");
            }
        }
        if self.processors == Processors::Auto && self.width.is_some_and(|width| lines[0].len() > width) {
            return Vec::new();
        }
        // No heading stands above no processors.
        lines[0].truncate(if now.cpus.is_empty() { 0 } else { usize::MAX });
        lines.map(Vec::from).to_vec()
    }
}

impl Reading {
    /// Count what came since an earlier reading. A processor may have gone off or on meanwhile,
    /// and an interrupt may have gone, so this goes by each counter that both readings have.
    pub(super) fn since(&mut self, old: &Reading) {
        for row in &mut self.rows {
            let Some(was) = old.rows.iter().find(|was| was.id == row.id) else { continue };
            let mut before = was.counts.iter().peekable();
            let mut cpus = self.cpus.iter_mut();
            for &(number, count) in &row.counts {
                // Both go by the order of the processors.
                while before.next_if(|was| was.0 < number).is_some() {}
                let Some(was) = before.next_if(|was| was.0 == number) else { continue };
                // A driver that is loaded again starts again from 0.
                let new = count.checked_sub(was.1).unwrap_or(count);
                row.delta = row.delta.wrapping_add(new);
                if let Some(cpu) = cpus.find(|cpu| cpu.number == number) {
                    cpu.delta = cpu.delta.wrapping_add(new);
                }
            }
        }
    }
}

fn title() -> String {
    let host = bu_sys::system_fields().map(|fields| fields[1].clone()).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64);
    let zone = std::env::var("TZ").ok();
    let zone = bu_time::Zone::load(zone.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc());
    let time = bu_time::Timestamp::new(now, 0).ok().and_then(|time| zone.format(time, "%Y-%m-%d %H:%M:%S%:z").ok());
    let host = bu_table::escape(host.as_bytes(), b"");
    format!("{} | {}", String::from_utf8_lossy(&host), time.unwrap_or_default())
}

/// The column that a key sorts by.
fn sorted_by(key: u8) -> Option<Key> {
    match key {
        b'i' => Some(Key::Irq),
        b't' => Some(Key::Total),
        b'd' => Some(Key::Delta),
        b'n' => Some(Key::Name),
        _ => None,
    }
}

/// Let the signals that end -b do so in order.
fn catch_ends() -> io::Result<()> {
    let action = guard::action(0);
    for signal in [SIGINT, SIGQUIT, SIGTERM, SIGHUP] {
        let mut old = Sigaction::default();
        sigaction(signal, None, Some(&mut old))?;
        // nohup(1) asks to go on after a hangup.
        if signal != SIGHUP || old.handler != SIG_IGN {
            sigaction(signal, Some(&action), None)?;
        }
    }
    Ok(())
}

/// Wait for the next table of -b. The terminal keeps its settings, so it gives a whole line.
fn pause(wait: Duration) -> io::Result<Event> {
    let start = Instant::now();
    let input = io::stdin();
    loop {
        if let Some(signal) = guard::take_stop() {
            return Ok(Event::Signal(signal));
        }
        // What is typed belongs to the job in the foreground. A pipe or a file has none.
        let ours = shell::foreground_group(0) == shell::own_group();
        // A signal can come just before the poll, which does not see it then.
        let left = wait.saturating_sub(start.elapsed()).min(Duration::from_millis(100));
        let ready = screen::poll_input(ours.then(|| input.as_fd()), left).and_then(|ready| {
            let mut key = [0];
            Ok(match ready {
                true if screen::read_input(input.as_fd(), &mut key)? == 0 => Some(Event::Eof),
                true => Some(Event::Key(key[0])),
                false => None,
            })
        });
        match ready {
            Ok(Some(event)) => return Ok(event),
            Ok(None) if start.elapsed() >= wait => return Ok(Event::Timeout),
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => {}
        }
    }
}

pub(super) fn run(parsed: &Parsed) -> Result<(), Failure> {
    let failed = |e: io::Error| Some(bu_diag::file_error(&e).to_string());
    let (mut batch, mut format, mut processors) = (false, Format::Table, Processors::Auto);
    let (mut wait, mut left) = (Duration::from_secs(3), None);
    for option in &parsed.options {
        let value = option.value.unwrap_or_default();
        match option.name {
            "batch" => batch = true,
            "json" => (batch, format) = (true, Format::Json),
            "cpu-stat" => {
                processors = match value.as_bytes() {
                    b"auto" => Processors::Auto,
                    b"always" => Processors::Always,
                    b"never" => Processors::Never,
                    _ => return Err(Some(format!("unsupported argument: {}", value.to_string_lossy()))),
                }
            }
            "delay" => {
                let failed = || format!("failed to parse delay argument: '{}'", value.to_string_lossy());
                wait = delay(value).ok_or_else(failed)?;
            }
            "iter" => {
                let failed = |bad| bu_intarg::message("failed to parse iter argument", value, bad);
                let count = bu_intarg::int32(value).map_err(failed)?;
                left = u32::try_from(count).ok().filter(|&count| count > 0);
            }
            _ => {}
        }
    }
    let mut choice = Choice::new(parsed, &[Key::Irq, Key::Total, Key::Delta, Key::Name])?;
    let mut last: Option<Reading> = None;
    let mut read = |choice: &Choice| -> Result<Reading, Failure> {
        let mut now = choice.read(None)?;
        if let Some(last) = &last {
            now.since(last);
        }
        last = Some(now.clone());
        now.sort(choice.sort);
        Ok(now)
    };
    let mut page = |choice: &Choice, width| -> Result<_, Failure> {
        let now = read(choice)?;
        Page { choice, processors, title: title(), width }.lines(&now, format).map_err(failed)
    };
    if batch {
        catch_ends().map_err(failed)?;
        let mut out = bu_sys::stdout();
        let mut over = false;
        loop {
            let width = if bu_sys::isatty(out.as_fd()) { bu_sys::terminal_columns(out.as_fd()) } else { None };
            // A serial line tells of no columns.
            let width = width.map(|cells| if cells == 0 { 80 } else { cells.into() });
            for line in page(&choice, width)?.0 {
                out.write_all(&line).and_then(|()| out.write_all(b"\n")).map_err(failed)?;
            }
            out.flush().map_err(failed)?;
            left = left.map(|left| left - 1);
            if over || left == Some(0) {
                return Ok(());
            }
            match pause(wait).map_err(failed)? {
                Event::Signal(_) => return Ok(()),
                // The original writes one more table then.
                Event::Key(b'q' | b'Q') => over = true,
                Event::Key(key) => choice.sort = sorted_by(key).unwrap_or(choice.sort),
                _ => {}
            }
        }
    }
    // A table that cannot be read says so before the screen changes.
    choice.read(None)?;
    let mut terminal = Terminal::open_in(InputMode::Prompt).map_err(|e| match e.raw_os_error() {
        Some(_) => Some(format!("no terminal for the screen and its keys, which -b does without: {}", bu_diag::file_error(&e))),
        None => failed(e),
    })?;
    let mut screen = Screen::new(bu_sys::stdout(), false).map_err(failed)?;
    screen.show_cursor(false).map_err(failed)?;
    loop {
        let (rows, cells) = terminal.window();
        let (mut lines, heading) = page(&choice, Some(cells))?;
        if let Some(line) = heading.and_then(|at| lines.get_mut(at)) {
            *line = [b"\x1b[7m", line.as_slice(), b"\x1b[m"].concat();
        }
        // The first line goes on below where the terminal is narrow.
        let rest = lines.split_off(1);
        let mut shown: Vec<_> = lines[0].chunks(cells).map(<[u8]>::to_vec).collect();
        shown.extend(rest);
        shown.truncate(rows);
        screen.draw(rows, cells, &shown, false).map_err(failed)?;
        left = left.map(|left| left - 1);
        if left == Some(0) {
            return Ok(());
        }
        match terminal.wait(wait).map_err(failed)? {
            Event::Key(b'q' | 0x1b | 0x04) | Event::Eof | Event::Signal(_) => return Ok(()),
            Event::Key(key) => choice.sort = sorted_by(key).unwrap_or(choice.sort),
            Event::Suspend => screen.suspend(&terminal, false).map_err(failed)?,
            _ => {}
        }
    }
}
