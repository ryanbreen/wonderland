//! What a session has read of its input ahead of the command that runs. Measured: a shell
//! command of ed reads on where the script goes on, and ed goes on after what it left.
use bu_screen::Terminal;
use bu_sys::screen;
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Seek, SeekFrom, Write},
    os::fd::AsFd,
    process::Stdio,
    rc::Rc,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

/// The bytes of the last read, and how many of them the session has used.
#[derive(Default)]
pub(crate) struct Typed {
    bytes: RefCell<Rc<Vec<u8>>>,
    used: Cell<usize>,
}
impl Typed {
    fn hold(&self, bytes: Vec<u8>) {
        *self.bytes.borrow_mut() = Rc::new(bytes);
        self.used.set(0);
    }
    /// Move a script that is a file back to the first byte that has no use yet.
    pub(crate) fn give_back(&self) -> bool {
        let Ok(mut file) = io::stdin().as_fd().try_clone_to_owned().map(File::from) else {
            return false;
        };
        let left = self.bytes.borrow().len() - self.used.get();
        let given = file.metadata().is_ok_and(|meta| meta.is_file())
            && file.seek(SeekFrom::Current(-(left as i64))).is_ok();
        if given {
            self.hold(Vec::new());
        }
        given
    }
    /// Run a command whose standard input is the rest of the session's.
    pub(crate) fn lend<T>(&self, run: impl FnOnce(Stdio) -> io::Result<T>) -> io::Result<T> {
        let rest = self.bytes.borrow()[self.used.get()..].to_vec();
        let stdin = io::stdin();
        if rest.is_empty() || stdin.is_terminal() || self.give_back() {
            return run(Stdio::inherit());
        }
        // A pipe takes nothing back, so the command gets another one, and what it leaves
        // there is read again.
        let (mut reader, mut writer) = io::pipe()?;
        let lent = reader.try_clone()?;
        let ended = AtomicBool::new(false);
        thread::scope(|scope| {
            let ended = &ended;
            scope.spawn(move || {
                let mut sent = writer.write_all(&rest);
                let mut block = [0; 4096];
                while sent.is_ok() && !ended.load(Ordering::Acquire) {
                    let ready = screen::poll_input(Some(stdin.as_fd()), Duration::from_millis(10));
                    let read = match ready {
                        Ok(false) => continue,
                        Ok(true) => screen::read_input(stdin.as_fd(), &mut block),
                        Err(error) => Err(error),
                    };
                    match read {
                        Ok(0) => break,
                        Ok(count) => sent = writer.write_all(&block[..count]),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => break,
                    }
                }
            });
            let result = run(lent.into());
            ended.store(true, Ordering::Release);
            let mut left = Vec::new();
            let read = reader.read_to_end(&mut left);
            self.hold(left);
            read.and(result)
        })
    }
}

/// The input of a session.
pub(crate) struct Script<'a> {
    pub(crate) tty: &'a Terminal,
    pub(crate) typed: Rc<Typed>,
    pub(crate) bytes: Rc<Vec<u8>>,
    /// How much one read may take. A pipe takes nothing back, so ed reads single bytes from
    /// it, and what follows its last command stays there for the next program.
    pub(crate) step: usize,
}
impl Read for Script<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.fill_buf()?.read(buf)?;
        self.consume(count);
        Ok(count)
    }
}
impl BufRead for Script<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.typed.used.get() >= self.typed.bytes.borrow().len() {
            let mut block = vec![0; self.step];
            let count = self.tty.read(&mut block)?;
            block.truncate(count);
            self.typed.hold(block);
        }
        self.bytes = self.typed.bytes.borrow().clone();
        Ok(&self.bytes[self.typed.used.get()..])
    }
    fn consume(&mut self, count: usize) {
        self.typed.used.set(self.typed.used.get() + count);
    }
}
