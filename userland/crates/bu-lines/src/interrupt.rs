//! Ctrl-C while a command or a search takes long.
use bu_sys::{
    handlers::guard,
    isatty,
    screen::{self, ISIG},
    set_terminal_attributes,
    signal::SIGINT,
    terminal::{Termios, TCSANOW},
    terminal_attributes,
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, PipeReader, Read},
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

/// What a command says that Ctrl-C ended.
pub(crate) const INTERRUPTED: &str = "Interrupted";

#[derive(Clone, Copy)]
enum Work {
    None,
    /// Short so far. Later than this it is long.
    Short(Instant),
    /// The terminal makes a signal of Ctrl-C.
    Long,
}
thread_local! {
    static WORK: Cell<Work> = const { Cell::new(Work::None) };
}
/// Keys that come sooner than this after another stay keys, in their order.
const LONG: Duration = Duration::from_millis(100);

/// The screen editor reads Ctrl-C as a key, and what takes long reads no keys. Some time
/// after this call the terminal makes a signal of it, when the work looks for one.
pub fn begin_work() {
    WORK.set(Work::Short(Instant::now() + LONG));
    crate::memory::begin();
}

/// Whether the work changed the terminal's modes.
pub fn end_work() -> bool {
    matches!(WORK.replace(Work::None), Work::Long)
}

/// Read keys in the middle of the work. `run` gets whether the work changed the modes.
pub fn rest<T>(run: impl FnOnce(bool) -> T) -> T {
    let work = WORK.replace(Work::None);
    let result = run(matches!(work, Work::Long));
    if !matches!(work, Work::None) {
        begin_work();
    }
    result
}

/// Whether the work goes on for a time that a user sees.
pub(crate) fn is_long() -> bool {
    matches!(WORK.get(), Work::Long)
}

const STEP: Duration = Duration::from_millis(20);
/// Wait for a time, but not so long that a Ctrl-C has to wait.
pub(crate) fn sleep_part(time: Duration) {
    std::thread::sleep(time.min(STEP));
}
/// Wait some milliseconds, or until Ctrl-C.
pub fn sleep(time: u64) {
    let (start, time) = (Instant::now(), Duration::from_millis(time));
    while !interrupted() {
        let left = time.saturating_sub(start.elapsed());
        if left.is_zero() {
            break;
        }
        sleep_part(left);
    }
}

/// Whether a signal asks the editor to stop what it does.
pub fn interrupted() -> bool {
    if matches!(WORK.get(), Work::Short(end) if end <= Instant::now()) {
        WORK.set(Work::Long);
        // Without a terminal there is no Ctrl-C, and the work goes on.
        let _ = allow_signals();
    }
    guard::stopping()
}

/// Take the Ctrl-C that asks the editor to stop, so that what comes after it runs. A signal
/// that ends the editor stays one.
pub(crate) fn take() -> bool {
    match guard::take_stop() {
        Some(SIGINT) => true,
        Some(signal) => {
            let own = i32::try_from(std::process::id());
            let _ = own.map(|own| bu_sys::process::kill(own, signal));
            false
        }
        None => false,
    }
}

/// All that a program writes to a pipe, or an error after Ctrl-C.
pub(crate) fn output_of(pipe: &mut PipeReader) -> crate::Result<Vec<u8>> {
    const STEP: Duration = Duration::from_millis(50);
    const FAILED: &str = "Cannot read filter output";
    let (mut data, mut block) = (Vec::new(), vec![0; 1 << 16]);
    loop {
        if interrupted() {
            return Err(INTERRUPTED);
        }
        match screen::poll_input(Some(pipe.as_fd()), STEP) {
            Ok(false) => continue,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // The read says what is wrong.
            Ok(true) | Err(_) => {}
        }
        match pipe.read(&mut block) {
            Ok(0) => return Ok(data),
            Ok(count) => {
                crate::value::fits(data.len() + count)?;
                data.extend_from_slice(&block[..count]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Err(FAILED),
        }
    }
}

fn allow_signals() -> io::Result<()> {
    let allow = |tty: BorrowedFd<'_>| {
        let modes = terminal_attributes(tty)?;
        let modes = Termios {
            c_lflag: modes.c_lflag | ISIG,
            ..modes
        };
        set_terminal_attributes(tty, TCSANOW, &modes)
    };
    // The keys come from here (bu_screen::Terminal).
    let stdin = io::stdin();
    if isatty(stdin.as_fd()) {
        return allow(stdin.as_fd());
    }
    let tty = File::options().read(true).write(true).open("/dev/tty")?;
    allow(tty.as_fd())
}
