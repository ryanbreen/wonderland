//! less(1) !, #, |, v, and s: commands of the shell, and copies of the input.
//! What stands on the terminal before and after them follows the captures.
use super::{command, display::Display, input::Source, options::Options, secure::Feature};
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

/// Run a line in the user's shell, or the shell alone if the line is empty.
/// Tell whether an interrupt ended it.
pub(crate) fn run(
    display: &mut Display,
    opt: &Options,
    command: &command::Command,
    said: &[u8],
    section: Option<Section<'_>>,
) -> io::Result<bool> {
    display.open(opt)?;
    display.leave(said)?;
    let shell = opt.env("SHELL").filter(|shell| !shell.is_empty());
    let shell = shell.unwrap_or_else(|| "/bin/sh".into());
    let mut cmd = Command::new(&shell);
    if !command.line.is_empty() || section.is_some() {
        cmd.arg("-c").arg(OsStr::from_bytes(&command.line));
        cmd.envs(command.variables.iter().map(|(name, value)| (name, value)));
    }
    if section.is_some() {
        cmd.stdin(Stdio::piped());
    } else if !bu_sys::isatty(io::stdin().as_fd()) {
        // The text comes from standard input, so the command reads the terminal.
        cmd.stdin(File::open("/dev/tty")?);
    }
    let done = display.stoppable(|| {
        let mut child = cmd.spawn()?;
        let mut sent = Ok(());
        if let (Some(section), Some(mut pipe)) = (section, child.stdin.take()) {
            // A command can stop reading before the end.
            let mut old = Sigaction::default();
            sigaction(SIGPIPE, Some(&Sigaction::ignore()), Some(&mut old))?;
            sent = section.src.copy(section.start, section.end, &mut pipe);
            sigaction(SIGPIPE, Some(&old), None)?;
        }
        child.wait()?;
        sent.or_else(|e| match e.kind() {
            io::ErrorKind::BrokenPipe => Ok(()),
            _ => Err(e),
        })
    });
    if let Err(e) = done {
        let mut err = io::stderr().lock();
        err.write_all(&super::told(shell.as_bytes(), io::stderr()))?;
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
    opt: &Options,
    text: &[u8],
) -> io::Result<Input> {
    if display.drawn {
        display.ask(text)?;
    } else {
        let mut out = io::stdout().lock();
        out.write_all(&super::told(text, io::stdout()))?;
        out.flush()?;
    }
    loop {
        match decoder.read(&mut display.tty, Duration::MAX)? {
            Input::Resize | Input::Timeout => (),
            Input::Suspend if opt.closed.has(Feature::Stop) => {
                display.enter()?;
            }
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
        match question(display, decoder, opt, &ask)? {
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

/// Read what is left of the input into the log, when less leaves the input or
/// quits. An interrupt ends that, and the log.
pub(crate) fn finish_log(
    display: &mut Display,
    opt: &Options,
    src: &mut Source,
    quits: bool,
) -> io::Result<()> {
    if !src.has_log() || src.eof {
        return Ok(());
    }
    if display.drawn {
        if quits {
            display.leave(b"")?;
        }
        display.say(b"Finishing logfile... (interrupt to abort)")?;
    }
    while !src.eof && !display.tty.stopping() {
        if !src.update()? {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if !src.eof && !quits {
        src.end_log();
        // With -K the interrupt is for less itself.
        if !opt.quit_intr && display.interrupted()? {
            display.bell(opt, false)?;
        }
    }
    Ok(())
}
