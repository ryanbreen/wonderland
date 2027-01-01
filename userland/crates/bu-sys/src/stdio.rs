//! Save inherited descriptors and SIGPIPE before Rust initializes std.
use super::{flag_word, ignore_sigpipe, set_disposition, signal, FlagWord};
use std::borrow::Cow;
use std::io::{self, Write};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

static CLOSED: AtomicU8 = AtomicU8::new(0);

const UNKNOWN: u8 = 0;
const DEFAULT: u8 = 1;
const IGNORED: u8 = 2;
static PIPE_ACTION: AtomicU8 = AtomicU8::new(UNKNOWN);

// POSIX exec preserves ignored signals and resets caught signals to default.
fn pipe_ignored() -> io::Result<bool> {
    let mut action = signal::Sigaction::default();
    signal::sigaction(signal::SIGPIPE, None, Some(&mut action))?;
    Ok(action.handler == signal::SIG_IGN)
}

extern "C" fn snapshot() {
    if let Ok(ignored) = pipe_ignored() {
        let action = if ignored { IGNORED } else { DEFAULT };
        PIPE_ACTION.store(action, Ordering::Relaxed);
    }
    let mut closed = 0;
    for fd in 0..=2 {
        if flag_word(fd, FlagWord::GetDescriptor, 0).is_err() {
            closed |= 1 << fd;
        }
    }
    CLOSED.store(closed, Ordering::Relaxed);
}

// The ordinary Breenix linker script has no constructor sections. Supply
// the weak bounds consumed by libbreenix-libc's crt::run_main directly.
// It walks this array before calling the compiler-generated C main, which
// enters Rust's runtime. Both Breenix targets use 64-bit function pointers.
// SAFETY: the array holds one function of the type that the start code calls.
#[cfg(target_os = "breenix")]
core::arch::global_asm!(
    ".pushsection .rodata.bu_stdio,\"a\"",
    ".p2align 3",
    ".globl __breenix_preinit_array_start, __breenix_preinit_array_end",
    "__breenix_preinit_array_start:",
    ".quad {snapshot}",
    "__breenix_preinit_array_end:",
    ".popsection",
    snapshot = sym snapshot,
);

// The static ARM64 musl probe with a callback in each ELF section ran
// only .init_array. Use its early constructor slot before Rust starts.
// tests/posix.rs checks the inherited EBADF across exec.
// SAFETY: each section is a list of such functions, and this adds one to it.
#[cfg(not(target_os = "breenix"))]
#[used]
#[cfg_attr(target_vendor = "apple", link_section = "__DATA,__mod_init_func")]
#[cfg_attr(target_os = "linux", link_section = ".init_array.00001")]
#[cfg_attr(target_os = "freebsd", link_section = ".preinit_array")]
static SNAPSHOT: extern "C" fn() = snapshot;

/// The action of SIGPIPE that the caller gave, instead of Rust's, which ignores it.
/// By default the signal ends a program whose reader has gone, without a word. A
/// caller that ignores it, as a service manager may, gets `write error: Broken pipe`
/// and a failure, as from any other failed write.
///
/// Call this or `quiet_sigpipe` at command entry, before writing output or applying
/// signal options.
pub fn default_sigpipe() -> io::Result<()> {
    match PIPE_ACTION.load(Ordering::Relaxed) {
        UNKNOWN => Err(io::Error::other("missing startup snapshot")),
        IGNORED => ignore_sigpipe(),
        _ => end_by_sigpipe(),
    }
}

/// End by SIGPIPE when a reader has gone, whatever the caller chose.
pub fn end_by_sigpipe() -> io::Result<()> {
    set_disposition(signal::SIGPIPE, signal::SIG_DFL).map(|_| ())
}

/// `default_sigpipe`, for a command that has no message of its own if that fails.
pub fn restore_sigpipe() {
    if let Err(error) = default_sigpipe() {
        crate::eprintln!("cannot restore SIGPIPE: {error}");
        std::process::exit(125);
    }
}

static QUIET: AtomicBool = AtomicBool::new(false);

/// `restore_sigpipe`, for a program whose original does not count a reader that has
/// gone as an error: when the caller ignores SIGPIPE, it goes on with its work, and
/// ends without a message and with its usual status.
pub fn quiet_sigpipe() {
    restore_sigpipe();
    QUIET.store(true, Ordering::Relaxed);
}

/// For a program whose original ignores the signal itself: it goes on as after
/// `quiet_sigpipe` with a caller that ignores it.
pub fn outlive_reader() -> io::Result<()> {
    ignore_sigpipe()?;
    PIPE_ACTION.store(IGNORED, Ordering::Relaxed);
    QUIET.store(true, Ordering::Relaxed);
    Ok(())
}

/// Whether this is the failed write that `quiet_sigpipe` passes over. Only what writes to
/// standard output or standard error can ask: a socket or a file can fail the same way.
pub(crate) fn quiet_pipe(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::BrokenPipe
        && QUIET.load(Ordering::Relaxed)
        && PIPE_ACTION.load(Ordering::Relaxed) == IGNORED
}

/// Whether a message of this program has codes of a character set other than UTF-8.
static CARRIES: AtomicBool = AtomicBool::new(false);
/// The last private character of Unicode has this number, and none of these is in any text.
const CARRIED: u32 = 0x10_ff00;

/// A byte of a message that is not in UTF-8, as a character, so that the message can be a `String`.
pub fn carry(byte: u8) -> char {
    CARRIES.store(true, Ordering::Relaxed);
    char::from_u32(CARRIED + u32::from(byte)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// A message as it is written, with the bytes that `carry` made characters of.
pub fn carried(message: &[u8]) -> Cow<'_, [u8]> {
    // In UTF-8, each of those characters has these two bytes first.
    const START: &[u8] = b"\xf4\x8f";
    if !CARRIES.load(Ordering::Relaxed) || !message.windows(2).any(|pair| pair == START) {
        return message.into();
    }
    let mut out = Vec::with_capacity(message.len());
    let mut rest = message;
    while let Some((&first, tail)) = rest.split_first() {
        rest = match rest {
            [0xf4, 0x8f, high @ 0xbc..=0xbf, low @ 0x80..=0xbf, after @ ..] => {
                out.push((high - 0xbc) << 6 | (low & 0x3f));
                after
            }
            _ => {
                out.push(first);
                tail
            }
        };
    }
    out.into()
}

/// Std's standard output or standard error, for a program that calls `quiet_sigpipe`.
pub struct Shown<W = io::StdoutLock<'static>>(W);

/// Standard output. An archive, or other data that is of no use when it is cut short,
/// goes to `DataOutput` instead.
pub fn stdout() -> Shown {
    Shown(io::stdout().lock())
}

/// Standard error, for messages.
pub fn messages() -> Shown<io::Stderr> {
    Shown(io::stderr())
}

impl Shown<io::Stderr> {
    pub fn lock(&self) -> Shown<io::StderrLock<'static>> {
        Shown(self.0.lock())
    }
}

impl<W: std::os::fd::AsFd> std::os::fd::AsFd for Shown<W> {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.as_fd()
    }
}

impl<W: Write> Write for Shown<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = match carried(bytes) {
            Cow::Borrowed(bytes) => self.0.write(bytes),
            Cow::Owned(codes) => self.0.write_all(&codes).map(|()| bytes.len()),
        };
        match written {
            Err(error) if quiet_pipe(&error) => Ok(bytes.len()),
            written => written,
        }
    }

    // Std's standard error keeps the parts of a message together in this one.
    fn write_fmt(&mut self, message: std::fmt::Arguments<'_>) -> io::Result<()> {
        if CARRIES.load(Ordering::Relaxed) {
            return self.write_all(message.to_string().as_bytes());
        }
        passed(self.0.write_fmt(message))
    }

    fn flush(&mut self) -> io::Result<()> {
        passed(self.0.flush())
    }
}

fn passed(written: io::Result<()>) -> io::Result<()> {
    match written {
        Err(error) if quiet_pipe(&error) => Ok(()),
        written => written,
    }
}

/// Run something that writes to a command, which can stop reading early, or to a
/// peer. The write then fails, and the signal does not end this program.
pub fn unbroken<T>(run: impl FnOnce() -> T) -> io::Result<T> {
    let mut old = signal::Sigaction::default();
    signal::sigaction(
        signal::SIGPIPE,
        Some(&signal::Sigaction::ignore()),
        Some(&mut old),
    )?;
    let result = run();
    signal::sigaction(signal::SIGPIPE, Some(&old), None)?;
    Ok(result)
}

/// `println!` and `print!` end here. A message that nobody can read, on a device that
/// is full or a closed pipe, ends the program with an error, as when a command's
/// output fails, unless `quiet_sigpipe` passes it over.
#[doc(hidden)]
pub fn tell(message: std::fmt::Arguments<'_>, end: &str) {
    let mut out = stdout();
    if let Err(error) = out
        .write_fmt(message)
        .and_then(|()| out.write_all(end.as_bytes()))
    {
        let name = std::env::args_os().next().unwrap_or_default();
        let name = std::path::Path::new(&name)
            .file_name()
            .unwrap_or(&name)
            .display();
        crate::eprintln!("{name}: write error: {}", crate::errno::reason(&error));
        std::process::exit(1);
    }
}

/// `eprintln!` and `eprint!` end here.
#[doc(hidden)]
pub fn say(message: std::fmt::Arguments<'_>, end: &str) {
    let mut out = messages().lock();
    let _ = out
        .write_fmt(message)
        .and_then(|()| out.write_all(end.as_bytes()));
}

/// Std's `eprintln!`, for every program: it does not panic when nobody can read the
/// message.
#[macro_export]
macro_rules! eprintln {
    () => { $crate::say(::std::format_args!(""), "\n") };
    ($($message:tt)*) => { $crate::say(::std::format_args!($($message)*), "\n") };
}

/// Std's `eprint!`, likewise.
#[macro_export]
macro_rules! eprint {
    ($($message:tt)*) => { $crate::say(::std::format_args!($($message)*), "") };
}

/// Std's `println!`, for every program: it reports a failed write, and does not panic.
#[macro_export]
macro_rules! println {
    () => { $crate::tell(::std::format_args!(""), "\n") };
    ($($message:tt)*) => { $crate::tell(::std::format_args!($($message)*), "\n") };
}

/// Std's `print!`, likewise.
#[macro_export]
macro_rules! print {
    ($($message:tt)*) => { $crate::tell(::std::format_args!($($message)*), "") };
}

/// Give a command what this one was started with: the action of SIGPIPE, and
/// the standard descriptors that were closed. A caller that gives the command
/// one of those descriptors uses `launch::redirect`, which marks it as open.
///
/// Capture the action after env or timeout has applied its options. Rust
/// resets SIGPIPE before running the child's pre_exec callbacks.
pub fn preserve_sigpipe(command: &mut Command) -> &mut Command {
    let ignored = pipe_ignored().map_err(|error| error.kind());
    // SAFETY: the callback reads captured scalars and an atomic, and calls only
    // close(2), sigaction(2), and sigsetops(3), which are async-signal-safe, so
    // it cannot meet a lock held at the fork. After exec nothing here uses the
    // numbers it closes. Std has no safe hook between fork and exec.
    unsafe {
        command.pre_exec(move || {
            close_missing();
            if ignored? {
                ignore_sigpipe()
            } else {
                end_by_sigpipe()
            }
        })
    }
}

fn ready(fd: u8) -> io::Result<()> {
    if CLOSED.load(Ordering::Relaxed) & (1 << fd) != 0 {
        return Err(io::Error::from_raw_os_error(crate::os::EBADF));
    }
    Ok(())
}

/// The number now has a file that this command chose.
pub(crate) fn opened(fd: u32) {
    CLOSED.fetch_and(!(1 << fd), Ordering::Relaxed);
}

/// Std opened /dev/null on each standard descriptor the caller had closed.
/// Close them again, for a command that uses the numbers itself.
pub(crate) fn close_missing() {
    let closed = CLOSED.swap(0, Ordering::Relaxed);
    for fd in 0..=2 {
        if closed & (1 << fd) != 0 {
            crate::shell::close(fd);
        }
    }
}

pub fn stdin() -> io::Result<io::StdinLock<'static>> {
    ready(0)?;
    Ok(io::stdin().lock())
}

/// A descriptor of its own for standard input, which reads no further than
/// its caller asks.
pub fn stdin_file() -> io::Result<std::fs::File> {
    ready(0)?;
    let copy = std::os::fd::AsFd::as_fd(&io::stdin()).try_clone_to_owned()?;
    Ok(copy.into())
}

pub fn stdout_ready() -> io::Result<()> {
    ready(1)
}

pub fn stderr() -> io::Result<Shown<io::StderrLock<'static>>> {
    ready(2)?;
    Ok(messages().lock())
}
