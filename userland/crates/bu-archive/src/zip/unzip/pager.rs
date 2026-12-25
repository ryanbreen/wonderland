//! Standard output, which -M shows one screenful at a time. The keys and the
//! prompt are those of the reference, from captures on a terminal.
use super::*;
use bu_sys::handlers::guard;
use bu_sys::screen::{ECHO, ICANON, VMIN, VTIME};
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIG_IGN};
use bu_sys::terminal::TCSANOW;
use std::os::fd::AsFd;

pub(super) struct Output {
    out: io::BufWriter<Box<dyn Write>>,
    page: Option<Page>,
}

struct Page {
    /// The lines of a screenful.
    lines: u64,
    /// The lines that are out.
    done: u64,
    /// After this many there is a prompt.
    stop: u64,
}

impl Output {
    pub fn new(paged: bool, out: Box<dyn Write>) -> Self {
        let paged = paged && io::stdout().is_terminal();
        let page = paged.then(|| {
            let size = bu_sys::terminal::window_size(io::stdout().as_fd());
            let rows = size.map_or(0, |s| s.ws_row);
            let lines = u64::from(if rows == 0 { 24 } else { rows })
                .saturating_sub(2)
                .max(1);
            Page {
                lines,
                done: 0,
                stop: lines,
            }
        });
        Self {
            out: io::BufWriter::new(out),
            page,
        }
    }

    /// Say how far it is, and wait for a key.
    fn wait(&mut self) -> Result<()> {
        let Some(page) = &mut self.page else {
            return Ok(());
        };
        // Keys pressed from here on do not show, also those before the prompt.
        let mut keys = Keys::new();
        self.out.flush()?;
        write!(bu_sys::messages(), "--More--({})", page.done)?;
        let more = loop {
            match keys.next() {
                Ok(Some(b'\n' | b'\r')) => break 1,
                Ok(Some(b' ')) => break page.lines,
                Ok(Some(b'q' | b'Q')) => break 0,
                Ok(Some(_)) => (),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => match guard::take_stop() {
                    Some(SIGINT) => return Err(io::Error::other(Exit(80))),
                    Some(signal) => {
                        drop(keys);
                        bu_sys::signal::kill(std::process::id() as i32, signal)?;
                        return Ok(());
                    }
                    None => (),
                },
                // Nobody can answer, so the rest comes at once.
                Ok(None) | Err(_) => break u64::MAX,
            }
        };
        drop(keys);
        write!(bu_sys::messages(), "\r{:57}\r", "")?;
        if more == 0 {
            return Err(io::Error::other(Exit(0)));
        }
        page.stop = page.done.saturating_add(more);
        Ok(())
    }
}

impl Write for Output {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let Some(page) = &mut self.page else {
            return self.out.write(data);
        };
        let line = data.iter().position(|&b| b == b'\n').map(|i| i + 1);
        let part = &data[..line.unwrap_or(data.len())];
        self.out.write_all(part)?;
        if line.is_some() {
            page.done += 1;
            if page.done == page.stop {
                self.wait()?;
            }
        }
        Ok(part.len())
    }
    fn flush(&mut self) -> Result<()> {
        self.out.flush()
    }
}

/// The keys of the terminal, or of standard input if this session has none,
/// one by one as they are pressed. A signal that ends the program puts the
/// terminal back first.
struct Keys {
    tty: Option<File>,
    actions: Vec<(i32, Sigaction)>,
}

impl Keys {
    fn new() -> Self {
        let open = || -> Result<_> {
            let tty = File::open("/dev/tty")
                .or_else(|_| io::stdin().as_fd().try_clone_to_owned().map(File::from))?;
            let saved = bu_sys::terminal_attributes(tty.as_fd())?;
            let mut single = saved;
            single.c_lflag &= !(ECHO | ICANON);
            single.c_cc[VMIN] = 1;
            single.c_cc[VTIME] = 0;
            guard::publish(tty.as_fd(), saved);
            bu_sys::set_terminal_attributes(tty.as_fd(), TCSANOW, &single)?;
            Ok(tty)
        };
        let mut actions = Vec::new();
        let ends = guard::action(0);
        for signal in [SIGINT, SIGQUIT, SIGTERM, SIGHUP] {
            let mut old = Sigaction::default();
            if sigaction(signal, None, Some(&mut old)).is_ok() && old.handler != SIG_IGN {
                let _ = sigaction(signal, Some(&ends), None);
                actions.push((signal, old));
            }
        }
        Self {
            tty: open().ok(),
            actions,
        }
    }
    /// None: there are no more.
    fn next(&mut self) -> Result<Option<u8>> {
        let Some(tty) = &mut self.tty else {
            return Ok(None);
        };
        let mut byte = [0];
        Ok((tty.read(&mut byte)? != 0).then_some(byte[0]))
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        guard::release();
        for (signal, old) in &self.actions {
            let _ = sigaction(*signal, Some(old), None);
        }
    }
}
