use super::Order;
use bu_sys::ScratchFile;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// Rows in order, in a file.
struct Run {
    file: ScratchFile,
    /// The length of the longest row.
    longest: usize,
}
pub fn exhausted() -> io::Error {
    io::Error::other("memory exhausted")
}
/// Memory for any row of a run. A merge gets all of its memory before it
/// writes, because the file that it writes can be one that was sorted.
fn buffer(longest: usize) -> io::Result<Vec<u8>> {
    let mut line = Vec::new();
    line.try_reserve_exact(longest + 1)
        .map_err(|_| exhausted())?;
    Ok(line)
}

struct Reader {
    stream: Box<dyn BufRead>,
    child: Option<Child>,
    line: Option<Vec<u8>>,
}
impl Reader {
    fn next(&mut self, end: u8) -> io::Result<()> {
        let mut line = self.line.take().unwrap_or_default();
        line.clear();
        if self.stream.read_until(end, &mut line)? != 0 {
            if line.last() == Some(&end) {
                line.pop();
            }
            self.line = Some(line);
        } else if let Some(c) = self.child.take() {
            finish(c)?
        }
        Ok(())
    }
}
impl Drop for Reader {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            self.stream = Box::new(io::empty());
            let _ = c.wait();
        }
    }
}
fn finish(mut child: Child) -> io::Result<()> {
    if !child.wait()?.success() {
        return Err(io::Error::other("temporary file compressor failed"));
    }
    Ok(())
}

pub struct Storage {
    pub dirs: Vec<PathBuf>,
    pub compressor: Option<std::ffi::OsString>,
    pub fan: usize,
    pub end: u8,
    serial: usize,
    levels: Vec<Vec<Run>>,
}
impl Default for Storage {
    fn default() -> Self {
        Self {
            dirs: vec![],
            compressor: None,
            fan: 8,
            end: b'\n',
            serial: 0,
            levels: vec![],
        }
    }
}
impl Storage {
    fn open(&self, r: &Run) -> io::Result<Reader> {
        let file = File::open(r.file.path())?;
        let line = Some(buffer(r.longest)?);
        let mut reader = if let Some(cmd) = &self.compressor {
            let mut child = Command::new(cmd)
                .arg("-d")
                .stdin(file)
                .stdout(Stdio::piped())
                .spawn()?;
            Reader {
                stream: Box::new(BufReader::new(child.stdout.take().unwrap())),
                child: Some(child),
                line,
            }
        } else {
            Reader {
                stream: Box::new(BufReader::new(file)),
                child: None,
                line,
            }
        };
        reader.next(self.end)?;
        Ok(reader)
    }
    fn create(
        &mut self,
        write: impl FnOnce(&mut dyn Write) -> io::Result<()>,
    ) -> io::Result<ScratchFile> {
        let dir = &self.dirs[self.serial % self.dirs.len()];
        let mut bytes = [0; 8];
        if !matches!(bu_sys::random_bytes(&mut bytes), Ok(8)) {
            return Err(io::Error::other("cannot obtain random bytes"));
        }
        let path = dir.join(format!(
            "sort-{:016x}-{}",
            u64::from_ne_bytes(bytes),
            self.serial
        ));
        self.serial += 1;
        let (run, f) = ScratchFile::create(path).map_err(|e| {
            io::Error::other(format!(
                "cannot create temporary file in {}: {}",
                bu_quote::diagnostic(dir),
                bu_diag::file_error(&e)
            ))
        })?;
        if let Some(cmd) = &self.compressor {
            let mut child = match Command::new(cmd)
                .stdin(Stdio::piped())
                .stdout(f.try_clone()?)
                .spawn()
            {
                Ok(child) => child,
                Err(e) if e.kind() == io::ErrorKind::NotFound && self.serial == 1 => {
                    eprintln!(
                        "sort: warning: cannot run {}: {}",
                        bu_quote::diagnostic(cmd),
                        bu_diag::file_error(&e)
                    );
                    self.compressor = None;
                    bu_io::buffered(f, |w| write(w))?;
                    return Ok(run);
                }
                Err(e) => return Err(e),
            };
            bu_sys::ignore_sigpipe()?;
            let result = bu_io::buffered(child.stdin.take().unwrap(), |w| write(w));
            let status = finish(child);
            bu_sys::default_sigpipe()?;
            result.map_err(|e| {
                io::Error::other(format!("write failed: {}", bu_diag::file_error(&e)))
            })?;
            status?;
        } else {
            bu_io::buffered(f, |w| write(w))?
        }
        Ok(run)
    }
    fn readers(&self, runs: &[Run]) -> io::Result<Vec<Reader>> {
        runs.iter().map(|r| self.open(r)).collect()
    }
    fn combine(&mut self, runs: Vec<Run>, order: &Order) -> io::Result<Run> {
        let inputs = self.readers(&runs)?;
        let longest = runs.iter().map(|r| r.longest).max().unwrap_or(0);
        let prev = buffer(longest)?;
        let end = self.end;
        let file = self.create(|out| merge(inputs, prev, end, order, out, false))?;
        Ok(Run { file, longest })
    }
    // Each level holds fewer than fan adjacent runs. Higher levels are older.
    // Even with a one-byte limit, neither the open set nor the path list grows linearly.
    pub fn spill(&mut self, rows: &mut Rows, order: &Order, presorted: bool) -> io::Result<()> {
        let end = self.end;
        rows.arrange(order, presorted);
        let mut run = Run {
            file: self.create(|out| rows.write(order, end, out, false))?,
            longest: rows.longest(),
        };
        rows.clear();
        for level in 0.. {
            if level == self.levels.len() {
                self.levels.push(vec![])
            }
            self.levels[level].push(run);
            if self.levels[level].len() < self.fan {
                break;
            }
            let full = std::mem::take(&mut self.levels[level]);
            run = self.combine(full, order)?;
        }
        Ok(())
    }
    pub fn spilled(&self) -> bool {
        !self.levels.is_empty()
    }
    pub fn prepare<'a>(
        &mut self,
        order: &'a Order,
    ) -> io::Result<impl FnOnce(&mut dyn Write) -> io::Result<()> + 'a> {
        let mut batch = vec![];
        for run in std::mem::take(&mut self.levels).into_iter().rev().flatten() {
            if batch.len() == self.fan {
                let one = self.combine(batch, order)?;
                batch = vec![one]
            }
            batch.push(run);
        }
        // The open descriptors keep the data alive. Drop the names before
        // writing stdout, where a closed pipe can terminate the process.
        let inputs = self.readers(&batch)?;
        let prev = buffer(batch.iter().map(|r| r.longest).max().unwrap_or(0))?;
        let end = self.end;
        Ok(move |out: &mut dyn Write| merge(inputs, prev, end, order, out, true))
    }
}

fn merge(
    mut readers: Vec<Reader>,
    mut prev: Vec<u8>,
    end: u8,
    order: &Order,
    out: &mut dyn Write,
    final_pass: bool,
) -> io::Result<()> {
    let mut first = true;
    loop {
        // min_by returns the first equal element, preserving run order.
        let Some((i, line)) = readers
            .iter()
            .enumerate()
            .filter_map(|(i, r)| r.line.as_ref().map(|l| (i, l)))
            .min_by(|a, b| order.cmp(a.1, b.1))
        else {
            return Ok(());
        };
        if first || !order.unique || !order.cmp(&prev, line).is_eq() {
            if final_pass {
                order.emit(out, line, end)?
            } else {
                out.write_all(line)?;
                out.write_all(&[end])?
            }
            if order.unique {
                prev.clone_from(line);
                first = false
            }
        }
        readers[i].next(end)?
    }
}
struct Row {
    rank: (u64, bool),
    /// The start and end of the row in the text.
    span: (usize, usize),
}
/// What a read added to the rows.
pub enum Step {
    Row,
    /// Nothing: the input ended.
    End,
    /// Part of a row, at most: there is no memory for the rest.
    Full,
}
/// Rows held in memory. The text of all of them is in one block, and sorting
/// needs no memory beside it, so the size is what the rows really take.
#[derive(Default)]
pub struct Rows {
    text: Vec<u8>,
    /// Where the text of whole rows ends. A row that is read in part follows.
    end: usize,
    rows: Vec<Row>,
}
impl Rows {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    fn longest(&self) -> usize {
        let lengths = self.rows.iter().map(|row| row.span.1 - row.span.0);
        lengths.max().unwrap_or(0)
    }
    pub fn size(&self) -> usize {
        self.text.len() + self.rows.len() * std::mem::size_of::<Row>()
    }
    /// Read one row. After `Full`, clear the rows and call again to go on with it.
    pub fn read(&mut self, input: &mut dyn BufRead, end: u8, order: &Order) -> io::Result<Step> {
        if self.rows.try_reserve(1).is_err() {
            return Ok(Step::Full);
        }
        let start = self.end;
        loop {
            let mut ready = match input.fill_buf() {
                Ok(ready) => ready,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            if ready.is_empty() {
                if self.text.len() == start {
                    return Ok(Step::End);
                }
                break;
            }
            if self.text.try_reserve(ready.len()).is_err() {
                return Ok(Step::Full);
            }
            let n = ready.read_until(end, &mut self.text)?;
            input.consume(n);
            if self.text.last() == Some(&end) {
                self.text.pop();
                break;
            }
        }
        self.end = self.text.len();
        self.rows.push(Row {
            rank: order.rank(&self.text[start..]),
            span: (start, self.end),
        });
        Ok(Step::Row)
    }
    /// Drop the rows. Keep their memory, and a row that is read in part.
    fn clear(&mut self) {
        self.text.drain(..self.end);
        self.end = 0;
        self.rows.clear();
    }
    /// Put the rows in order, and drop the ones that -u leaves out.
    pub fn arrange(&mut self, order: &Order, presorted: bool) {
        let text = &self.text;
        let line = |row: &Row| &text[row.span.0..row.span.1];
        if !presorted {
            // The place in the input settles ties, which keeps their order.
            self.rows.sort_unstable_by(|a, b| {
                order
                    .ranked((&a.rank, line(a)), (&b.rank, line(b)))
                    .then(a.span.cmp(&b.span))
            });
        }
        if order.unique {
            self.rows
                .dedup_by(|a, b| order.cmp(line(a), line(b)).is_eq())
        }
    }
    pub fn write(
        &self,
        order: &Order,
        end: u8,
        out: &mut dyn Write,
        final_pass: bool,
    ) -> io::Result<()> {
        for row in &self.rows {
            let line = &self.text[row.span.0..row.span.1];
            if final_pass {
                order.emit(out, line, end)?
            } else {
                out.write_all(line)?;
                out.write_all(&[end])?
            }
        }
        Ok(())
    }
}
