//! less(1) !, #, |, v, and s: commands of the shell, and copies of the input.
//! What stands on the terminal before and after them follows the captures.
use super::{display::Display, input::Source, names, options::Options};
use bu_screen::{Decoder, Input, Key};
use bu_sys::signal::{sigaction, Sigaction, SIGPIPE};
use std::{
    ffi::{OsStr, OsString},
    fs::{File, OpenOptions},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    },
    process::{Command, Stdio},
    time::Duration,
};

/// The part of the text that a command reads.
pub(crate) struct Section<'a> {
    pub src: &'a mut Source,
    pub start: usize,
    pub end: usize,
}

/// A command with the file in the place of `%`, and the one before in the place
/// of `#`, which stays if there is none. Two of them stand for one.
pub(crate) fn with_names(line: &[u8], file: &OsStr, previous: Option<&OsStr>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rest = line;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        match c {
            b'%' | b'#' if tail.first() == Some(&c) => {
                out.push(c);
                rest = &tail[1..];
            }
            b'%' => out.extend(names::quoted(file.as_bytes())),
            b'#' => out.extend(previous.map_or_else(|| vec![c], |s| names::quoted(s.as_bytes()))),
            _ => out.push(c),
        }
    }
    out
}

/// Run a line in the user's shell, or the shell alone if the line is empty.
/// Tell whether an interrupt ended it.
pub(crate) fn run(
    display: &mut Display,
    opt: &Options,
    line: &[u8],
    said: &[u8],
    section: Option<Section<'_>>,
) -> io::Result<bool> {
    display.open(opt)?;
    display.leave(said)?;
    let shell = opt.env("SHELL").filter(|shell| !shell.is_empty());
    let shell = shell.unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = Command::new(&shell);
    if !line.is_empty() || section.is_some() {
        cmd.arg("-c").arg(OsStr::from_bytes(line));
    }
    if section.is_some() {
        cmd.stdin(Stdio::piped());
    } else if !bu_sys::isatty(io::stdin().as_fd()) {
        // The text comes from standard input, so the command reads the terminal.
        cmd.stdin(File::open("/dev/tty")?);
    }
    let done = display.stoppable(|| {
        let mut child = cmd.spawn()?;
        if let (Some(section), Some(mut pipe)) = (section, child.stdin.take()) {
            // A command can stop reading before the end.
            let mut old = Sigaction::default();
            sigaction(SIGPIPE, Some(&Sigaction::ignore()), Some(&mut old))?;
            let sent = section.src.copy(section.start, section.end, &mut pipe);
            sigaction(SIGPIPE, Some(&old), None)?;
            sent.or_else(|e| match e.kind() {
                io::ErrorKind::BrokenPipe => Ok(()),
                _ => Err(e),
            })?;
        }
        child.wait()
    });
    if let Err(e) = done {
        let mut err = io::stderr().lock();
        err.write_all(&super::told(shell.as_bytes()))?;
        writeln!(err, ": {}", bu_diag::file_error(&e))?;
    }
    display.enter()
}

/// Say that a command is done, and wait. A key that is a command comes back.
pub(crate) fn done(
    display: &mut Display,
    decoder: &mut Decoder,
    mark: u8,
) -> io::Result<Option<Input>> {
    let mut out = io::stdout().lock();
    out.write_all(&[mark])?;
    out.write_all(b"done")?;
    out.write_all(super::RETURN)?;
    out.flush()?;
    drop(out);
    let input = decoder.read(&mut display.tty, Duration::MAX)?;
    println!();
    Ok(match input {
        Input::Key(Key::Enter | Key::Byte(b' ')) => None,
        Input::Signal(bu_sys::signal::SIGINT) => None,
        input => Some(input),
    })
}

/// Ask something that one key answers. The question stands in the last row, or
/// under what is on the terminal if less has shown nothing yet.
pub(crate) fn question(
    display: &mut Display,
    decoder: &mut Decoder,
    text: &[u8],
) -> io::Result<Input> {
    if display.drawn {
        display.ask(text)?;
    } else {
        let mut out = io::stdout().lock();
        out.write_all(&super::told(text))?;
        out.flush()?;
    }
    loop {
        match decoder.read(&mut display.tty, Duration::MAX)? {
            Input::Resize | Input::Timeout => (),
            Input::Suspend => display.suspend()?,
            input => {
                if !display.drawn {
                    println!();
                }
                return Ok(input);
            }
        }
    }
}

/// What opening a log came to.
pub(crate) enum Log {
    Open,
    None,
    /// The reason why there is none.
    Refused(Vec<u8>),
    Quit,
}

/// Start to keep a copy of the input in `name`, unless the one who is asked
/// about a file that is there does not want that.
pub(crate) fn open_log(
    display: &mut Display,
    decoder: &mut Decoder,
    opt: &mut Options,
    src: &mut Source,
    name: OsString,
    over: bool,
) -> io::Result<Log> {
    let shown = super::layout::printable(name.as_bytes());
    let mut options = OpenOptions::new();
    options.write(true).mode(0o644);
    let mut ask = [
        b"Warning: \"",
        shown.as_slice(),
        b"\" exists; Overwrite, Append, Don't log, or Quit? ",
    ]
    .concat();
    // A name that appears in the meantime is asked about as well.
    let file = loop {
        if over {
            break options.create(true).truncate(true).open(&name);
        }
        match options.clone().create_new(true).open(&name) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            file => break file,
        }
        match question(display, decoder, &ask)? {
            Input::Key(Key::Byte(b'o' | b'O')) => break options.truncate(true).open(&name),
            Input::Key(Key::Byte(b'a' | b'A')) => break options.append(true).open(&name),
            Input::Key(Key::Byte(b'd' | b'D')) => return Ok(Log::None),
            Input::Key(Key::Byte(b'q' | b'Q')) | Input::Signal(_) | Input::Eof => {
                return Ok(Log::Quit)
            }
            _ => {
                ask = b"Overwrite, Append, Don't log, or Quit? (Type \"O\", \"A\", \"D\" or \"Q\") "
                    .to_vec()
            }
        }
    };
    match file {
        Ok(file) => {
            src.keep_log(file)?;
            opt.logging = Some(name);
            Ok(Log::Open)
        }
        Err(_) => Ok(Log::Refused(
            [b"Cannot write to \"", shown.as_slice(), b"\""].concat(),
        )),
    }
}

/// Read what is left of the input into the log. An interrupt ends that.
pub(crate) fn finish_log(display: &mut Display, src: &mut Source) -> io::Result<()> {
    if !src.has_log() || src.eof {
        return Ok(());
    }
    if display.drawn {
        display.leave(b"")?;
        display.say(b"Finishing logfile... (interrupt to abort)")?;
    }
    while !src.eof && !display.tty.stopping() {
        if !src.update()? {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::with_names;
    use std::ffi::OsStr;

    #[test]
    fn names_in_a_command() {
        let line =
            |text: &str| with_names(text.as_bytes(), OsStr::new("a b"), Some(OsStr::new("c")));
        assert_eq!(line("wc % #"), b"wc a\\ b c");
        assert_eq!(line("date +%%d ##"), b"date +%d #");
        assert_eq!(with_names(b"ls #", OsStr::new("a"), None), b"ls #");
    }
}
