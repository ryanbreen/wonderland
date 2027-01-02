//! stdbuf(1) exports canonical decimal byte counts or L. Keep ordinary
//! streams on their existing paths when the caller makes no request.
use std::{
    cell::RefCell,
    fs::File,
    io::{self, BufRead, LineWriter, Read, Write},
    os::fd::AsFd,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock},
};

fn size(value: &str) -> Option<usize> {
    value.parse().ok().filter(|&n| n <= isize::MAX as usize)
}

/// Text that is written when there is a block of it. In one of `BufWriter`, each word or line
/// takes a call to be copied.
pub struct Block<W: Write> {
    /// The room for text, and how much of it is taken.
    room: Box<[u8]>,
    len: usize,
    sink: W,
    /// Whether the room may grow when it is full for the first time, if this is a file.
    grows: bool,
}
impl<W: Write> Block<W> {
    fn new(size: usize, sink: W) -> Self {
        Self {
            room: vec![0; size].into(),
            len: 0,
            sink,
            grows: false,
        }
    }
    /// Nobody waits for what goes to a file, and fewer writes take less time.
    #[cold]
    fn grow(&mut self) {
        self.grows = false;
        let stdout = io::stdout().as_fd().try_clone_to_owned().map(File::from);
        if stdout.is_ok_and(|file| file.metadata().is_ok_and(|m| m.is_file())) {
            self.room = vec![0; 1 << 16].into();
        }
    }
    /// Write what is held. What an error leaves is held on.
    fn send(&mut self) -> io::Result<()> {
        let mut done = 0;
        let result = loop {
            if done == self.len {
                break Ok(());
            }
            match self.sink.write(&self.room[done..self.len]) {
                Ok(0) => break Err(io::ErrorKind::WriteZero.into()),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        self.room.copy_within(done..self.len, 0);
        self.len -= done;
        result
    }
    /// Hold a text. One that is a block of its own is not held.
    #[inline]
    fn hold(&mut self, text: &[u8]) -> io::Result<bool> {
        if text.len() > self.room.len() - self.len {
            self.send()?;
            if self.grows {
                self.grow();
            }
        }
        let fits = text.len() < self.room.len();
        if fits {
            bu_bytes::copy(&mut self.room[self.len..self.len + text.len()], text);
            self.len += text.len();
        }
        Ok(fits)
    }
}
impl<W: Write> Write for Block<W> {
    fn write(&mut self, text: &[u8]) -> io::Result<usize> {
        if !self.hold(text)? {
            return self.sink.write(text);
        }
        Ok(text.len())
    }
    #[inline]
    fn write_all(&mut self, text: &[u8]) -> io::Result<()> {
        if !self.hold(text)? {
            return self.sink.write_all(text);
        }
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.send()?;
        self.sink.flush()
    }
}
impl<W: Write> Drop for Block<W> {
    fn drop(&mut self) {
        let _ = self.send();
    }
}

/// The size of a block, unless somebody asks for another one.
const USUAL: usize = 8192;

/// The block that `standard_output` fills, for a message that must come after it.
trait Held {
    fn send(&self);
}
impl<W: Write> Held for RefCell<Block<W>> {
    fn send(&self) {
        if let Ok(mut block) = self.try_borrow_mut() {
            // What cannot be written is an error of the next write.
            let _ = block.send();
        }
    }
}
thread_local! {
    static HELD: RefCell<Option<Rc<dyn Held>>> = const { RefCell::new(None) };
}
/// Write what standard output holds, so that a message comes in its place where both go to
/// one file or terminal.
pub fn send_held() {
    if let Some(held) = HELD.with(|held| held.borrow().clone()) {
        held.send();
    }
}

pub enum Output<W: Write> {
    Block(Rc<RefCell<Block<W>>>),
    Line(LineWriter<W>),
}
impl<W: Write> Output<W> {
    /// A terminal gets each line at once, so that a filter answers what is typed.
    pub fn stdout(sink: W) -> Self {
        let lines = bu_sys::isatty(io::stdout().as_fd());
        Self::new(sink, "_STDBUF_O", if lines { "L" } else { "" })
    }
    fn new(sink: W, key: &str, default: &str) -> Self {
        let mode = std::env::var(key).unwrap_or_else(|_| default.into());
        if mode == "L" {
            return Self::Line(LineWriter::new(sink));
        }
        let asked = size(&mode);
        let mut block = Block::new(asked.unwrap_or(USUAL), sink);
        block.grows = asked.is_none() && key == "_STDBUF_O";
        Self::Block(Rc::new(RefCell::new(block)))
    }
}
impl<W: Write> Write for Output<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Block(w) => w.borrow_mut().write(b),
            Self::Line(w) => w.write(b),
        }
    }
    #[inline]
    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Self::Block(w) => w.borrow_mut().write_all(b),
            Self::Line(w) => w.write_all(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Block(w) => w.borrow_mut().flush(),
            Self::Line(w) => w.flush(),
        }
    }
}
pub fn stderr() -> io::Result<Output<bu_sys::Shown<io::StderrLock<'static>>>> {
    Ok(Output::new(bu_sys::stderr()?, "_STDBUF_E", "0"))
}
pub fn standard_output<W: Write + 'static>(
    sink: W,
    f: impl FnOnce(&mut Output<W>) -> io::Result<()>,
) -> io::Result<()> {
    let _lock = io::stdout().lock();
    let mut out = Output::stdout(sink);
    let outer = match &out {
        Output::Block(block) => HELD.replace(Some(block.clone())),
        Output::Line(_) => None,
    };
    let result = f(&mut out).and(out.flush());
    // After an error, nothing more is written.
    if let Output::Block(w) = &out {
        w.borrow_mut().len = 0;
        HELD.replace(outer);
    }
    result
}
pub fn stdout(f: impl FnOnce(&mut Output<bu_sys::Stdout>) -> io::Result<()>) -> io::Result<()> {
    standard_output(bu_sys::Stdout, f)
}

// Multiple "-" operands can be alive together. Share the descriptor and
// read cursor. Each fill_buf borrower retains the backing block until consume.
struct Input {
    file: File,
    block: Arc<[u8]>,
    start: usize,
    end: usize,
}
static INPUT: OnceLock<Mutex<Input>> = OnceLock::new();
struct Reader {
    input: &'static Mutex<Input>,
    view: Option<Arc<[u8]>>,
}
impl BufRead for Reader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.view = None;
        let mut guard = self.input.lock().unwrap();
        let Input {
            file,
            block,
            start,
            end,
        } = &mut *guard;
        if start == end {
            *end = file.read(Arc::make_mut(block))?;
            *start = 0;
        }
        Ok(&self.view.insert(block.clone())[*start..*end])
    }
    fn consume(&mut self, n: usize) {
        let mut input = self.input.lock().unwrap();
        input.start = (input.start + n).min(input.end);
        self.view = None;
    }
}
impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.view = None;
        let mut input = self.input.lock().unwrap();
        if input.start == input.end && buf.len() >= input.block.len() {
            return input.file.read(buf);
        }
        drop(input);
        let n = self.fill_buf()?.read(buf)?;
        self.consume(n);
        Ok(n)
    }
}
pub fn stdin() -> io::Result<Box<dyn BufRead>> {
    let lock = bu_sys::stdin()?;
    let Some(n) = std::env::var("_STDBUF_I").ok().and_then(|v| size(&v)) else {
        return Ok(Box::new(lock));
    };
    if INPUT.get().is_none() {
        let file = File::from(lock.as_fd().try_clone_to_owned()?);
        let _ = INPUT.set(Mutex::new(Input {
            file,
            block: vec![0; n.max(1)].into(),
            start: 0,
            end: 0,
        }));
    }
    Ok(Box::new(Reader {
        input: INPUT.get().unwrap(),
        view: None,
    }))
}

#[test]
fn a_block_holds_what_an_error_leaves() {
    // This takes three bytes at a time, and fails at each third call.
    struct Slow(Vec<u8>, usize);
    impl Write for Slow {
        fn write(&mut self, text: &[u8]) -> io::Result<usize> {
            self.1 += 1;
            if self.1 % 3 == 0 {
                return Err(io::ErrorKind::StorageFull.into());
            }
            let count = text.len().min(3);
            self.0.extend_from_slice(&text[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let whole: Vec<u8> = (0..200).collect();
    for size in [0, 1, 10, 64] {
        let mut block = Block::new(size, Slow(vec![], 0));
        let mut rest = whole.as_slice();
        while !rest.is_empty() {
            let count = rest.len().min(1 + rest.len() % 13);
            if let Ok(count) = block.write(&rest[..count]) {
                rest = &rest[count..];
            }
        }
        while block.flush().is_err() {}
        assert!(block.sink.0 == whole);
    }
}
