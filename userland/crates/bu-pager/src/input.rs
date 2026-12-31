//! less(1) INPUT PREPROCESSOR. Keep the file name out of shell source:
//! substitute a quoted positional parameter and pass the original bytes as argv.
use super::{
    command::Open,
    filter::Hidden,
    names,
    options::{Options, Processing},
    secure::Feature,
};
use bu_sys::signal::{sigaction, Sigaction, SIGINT, SIGQUIT};
use std::os::unix::fs::MetadataExt;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            process::ExitStatusExt,
        },
    },
    process::{Child, Command, Stdio},
    time::Duration,
};

/// A command with a quoted parameter in each place of `%s`, and how many it has.
fn command(template: &[u8]) -> Option<(OsString, usize)> {
    let mut script = Vec::new();
    let mut rest = template;
    let mut used = 0;
    let mut open = Open::default();
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b != b'%' {
            open.take_up(b);
            script.push(b);
            continue;
        }
        match rest.split_first() {
            Some((b'%', more)) => {
                open.take_up(b'%');
                script.push(b'%');
                rest = more;
            }
            Some((b's', more)) => {
                used += 1;
                // Quotes of the command end before the parameter, and start again behind it.
                let quote = open.quote();
                script.extend(quote);
                script.extend(format!("\"${used}\"").bytes());
                script.extend(quote);
                rest = more;
            }
            _ => return None,
        }
    }
    Some((OsString::from_vec(script), used))
}

/// Run a command that an interrupt from the keyboard ends without ending less, unless
/// -K asks for that.
fn uninterrupted<T>(opt: &Options, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    let mut before = Vec::new();
    for signal in [SIGINT, SIGQUIT].into_iter().filter(|_| !opt.quit_intr) {
        let mut old = Sigaction::default();
        // A handler is not inherited, so the command still ends.
        sigaction(signal, Some(&Sigaction::counted()), Some(&mut old))?;
        before.push((signal, old));
    }
    let done = run();
    for (signal, old) in before {
        sigaction(signal, Some(&old), None)?;
    }
    done
}

fn argument(name: &OsStr) -> OsString {
    names::os(names::argument(name.as_bytes()))
}

/// LESSOPEN: what stands before the command says how to run it.
struct Opener {
    pipe: bool,
    double: bool,
    dash: bool,
    script: OsString,
}
impl Opener {
    /// The one for a file, if there is one.
    fn of(name: &OsStr, opt: &Options) -> Option<Self> {
        if opt.more || opt.no_open || opt.closed.has(Feature::Lessopen) {
            return None;
        }
        Self::read(opt).filter(|opener| opener.dash || name != "-")
    }
    fn read(opt: &Options) -> Option<Self> {
        let spec = opt.env("LESSOPEN")?;
        let mut template = spec.as_bytes();
        let pipe = template.starts_with(b"|");
        let double = template.starts_with(b"||");
        template = &template[usize::from(pipe) + usize::from(double)..];
        let dash = template.starts_with(b"-");
        let (script, places) = command(&template[usize::from(dash)..])?;
        (places == 1).then_some(Self {
            pipe,
            double,
            dash,
            script,
        })
    }
}

/// What is wrong with LESSOPEN. The files are shown as they are then.
pub(crate) fn opener_trouble(opt: &Options) -> Option<&'static str> {
    let set = opt.env("LESSOPEN").is_some_and(|spec| !spec.is_empty());
    let off = opt.more || opt.no_open || opt.closed.has(Feature::Lessopen);
    (set && !off && Opener::read(opt).is_none())
        .then_some("LESSOPEN ignored: must contain exactly one %s")
}

/// The file that LESSOPEN named did not open.
#[derive(Debug)]
pub(crate) struct Replacement(pub OsString, pub io::Error);
impl std::fmt::Display for Replacement {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.1.fmt(f)
    }
}
impl std::error::Error for Replacement {}

/// A device, or anything else that needs -f.
#[derive(Debug)]
pub(crate) struct Irregular;
impl std::fmt::Display for Irregular {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("not a regular file")
    }
}
impl std::error::Error for Irregular {}

pub(crate) struct InputFile {
    file: File,
    child: Option<Child>,
    /// What waits for the first bytes of a preprocessor.
    choice: Option<Choice>,
    /// Those bytes, which decided that it stands for the file.
    start: Vec<u8>,
    /// LESSCLOSE, with the names for it: the file's own, and what stood for it.
    closer: Option<(OsString, OsString, OsString)>,
}

/// What to do when a preprocessor begins to write, or ends without it.
struct Choice {
    name: OsString,
    special: bool,
    double: bool,
    closer: Option<(OsString, OsString, OsString)>,
    /// It wrote nothing, and its status is still to come.
    silent: bool,
}

impl Drop for InputFile {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // A preprocessor can be an unbounded producer. Reap only our child.
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some((script, name, replacement)) = self.closer.take() {
            let mut cmd = Command::new("/bin/sh");
            cmd.arg("-c").arg(script).arg("lessclose");
            let _ = cmd.arg(name).arg(replacement).status();
        }
    }
}

/// Whether opening a file takes something from it that can be read only once.
pub(crate) fn read_once(name: &OsStr, opt: &Options) -> bool {
    let special = || {
        let kind = std::fs::metadata(name).map(|meta| meta.file_type());
        kind.is_ok_and(|kind| !kind.is_file() && !kind.is_dir())
    };
    name == "-" || (opt.force || Opener::of(name, opt).is_some()) && special()
}

impl InputFile {
    /// Open a file to page through it, which takes -f for a special file.
    pub fn examine(name: &OsStr, opt: &Options) -> io::Result<Self> {
        Self::prepared(name, opt, opt.force)
    }
    pub fn open(name: &OsStr, opt: &Options) -> io::Result<Self> {
        Self::prepared(name, opt, true)
    }
    fn plain(name: &OsStr, special: bool) -> io::Result<Self> {
        if !special && name != "-" {
            // Opening a pipe with a name would wait for a writer.
            let kind = std::fs::metadata(name)?.file_type();
            if !kind.is_file() && !kind.is_dir() {
                return Err(io::Error::other(Irregular));
            }
        }
        let file = if name == "-" {
            File::from(io::stdin().as_fd().try_clone_to_owned()?)
        } else {
            File::open(name)?
        };
        // A read-only open can succeed on a directory. Reject it while the
        // caller can still skip this operand in either output path.
        if file.metadata()?.is_dir() {
            return Err(io::ErrorKind::IsADirectory.into());
        }
        Ok(Self {
            file,
            child: None,
            choice: None,
            start: Vec::new(),
            closer: None,
        })
    }
    /// What runs when the file closes, if something stood in its place.
    fn closer(
        name: &OsStr,
        replacement: &OsStr,
        opt: &Options,
    ) -> Option<(OsString, OsString, OsString)> {
        let spec = opt.env("LESSCLOSE").filter(|spec| !spec.is_empty())?;
        let (script, places) = command(spec.as_bytes())?;
        (places <= 2).then(|| (script, argument(name), argument(replacement)))
    }

    fn prepared(name: &OsStr, opt: &Options, special: bool) -> io::Result<Self> {
        let Some(opener) = Opener::of(name, opt) else {
            return Self::plain(name, special);
        };
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(&opener.script).arg("lessopen");
        cmd.arg(argument(name));
        if opener.pipe {
            let mut child = cmd.stdout(Stdio::piped()).spawn()?;
            let fd: OwnedFd = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("missing preprocessor output"))?
                .into();
            return Ok(Self {
                file: File::from(fd),
                child: Some(child),
                choice: Some(Choice {
                    name: name.to_owned(),
                    special,
                    double: opener.double,
                    closer: Self::closer(name, OsStr::new("-"), opt),
                    silent: false,
                }),
                start: Vec::new(),
                closer: None,
            });
        }
        let output = uninterrupted(opt, || cmd.stdin(Stdio::inherit()).output())?.stdout;
        let replacement = output.split(|&b| b == b'\n').next().unwrap_or_default();
        if replacement.is_empty() {
            return Self::plain(name, special);
        }
        let replacement = OsStr::from_bytes(replacement);
        let mut input = Self::plain(replacement, special)
            .map_err(|e| io::Error::new(e.kind(), Replacement(replacement.to_owned(), e)))?;
        input.closer = Self::closer(name, replacement, opt);
        Ok(input)
    }

    /// Whether a preprocessor has yet to begin.
    pub fn waits(&self) -> bool {
        self.choice.is_some()
    }
    /// Whether it is known what stands for the file, after a wait of at most `timeout`.
    /// It is read only then.
    pub fn settled(&mut self, timeout: Duration) -> io::Result<bool> {
        let (Some(choice), Some(child)) = (&mut self.choice, &mut self.child) else {
            return Ok(true);
        };
        if !choice.silent {
            let mut start = vec![0; BLOCK];
            let ready = bu_sys::screen::poll_input(Some(self.file.as_fd()), timeout);
            let count = ready.and_then(|ready| match ready {
                true => self.file.read(&mut start).map(Some),
                false => Ok(None),
            });
            match count {
                Ok(Some(0)) => choice.silent = true,
                Ok(Some(count)) => {
                    start.truncate(count);
                    self.start = start;
                    self.closer = choice.closer.take();
                    self.choice = None;
                    return Ok(true);
                }
                Ok(None) => return Ok(false),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        let Some(status) = child.try_wait()? else {
            std::thread::sleep(timeout.min(Duration::from_millis(2)));
            return Ok(false);
        };
        // One that writes nothing leaves the file as it is, or empty for `||`.
        if choice.double && status.success() {
            self.closer = choice.closer.take();
            self.choice = None;
        } else {
            *self = Self::plain(&choice.name, choice.special)?;
        }
        Ok(true)
    }
    /// Wait until it is known, where nobody can type.
    pub fn settle(mut self) -> io::Result<Self> {
        while !self.settled(Duration::from_secs(1))? {}
        Ok(self)
    }

    /// Whether the start of a plain file looks like no text: more than five of
    /// its first bytes have no place in a text.
    pub fn is_binary(&mut self, opt: &Options) -> io::Result<bool> {
        if !self.file.metadata()?.is_file() || self.child.is_some() {
            return Ok(false);
        }
        let mut start = Vec::new();
        let at = self.file.stream_position()?;
        Read::take(&self.file, 256).read_to_end(&mut start)?;
        self.file.seek(SeekFrom::Start(at))?;
        Ok(super::charset::binaries(&start, opt) > 5)
    }

    /// What to say about a preprocessor that has written everything and failed.
    pub fn trouble(&mut self) -> Option<String> {
        let status = self.child.as_mut()?.wait().ok()?;
        let code = status.code().or_else(|| Some(128 + status.signal()?))?;
        (code != 0).then(|| format!("Input preprocessor failed (status {code})"))
    }

    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.start.is_empty() {
            return self.file.read(buf);
        }
        let count = self.start.len().min(buf.len());
        buf[..count].copy_from_slice(&self.start[..count]);
        self.start.drain(..count);
        Ok(count)
    }

    pub fn copy(&mut self, out: &mut impl Write) -> io::Result<()> {
        let mut buf = vec![0; BLOCK];
        loop {
            let n = self.read(&mut buf)?;
            if n == 0 {
                return Ok(());
            }
            out.write_all(&buf[..n])?;
        }
    }
}

// Local I/O policy: index newline positions relative to 16 KiB blocks.
// Cache the active block for a file. Retain pipe data for backward paging.
const BLOCK: usize = 16 * 1024;

pub(crate) struct Source {
    input: InputFile,
    data: Vec<u8>,
    base: usize,
    origin: usize,
    block_size: usize,
    pipe_limit: usize,
    discarded: usize,
    trim_cr: bool,
    pub total: Option<usize>,
    /// What the patterns of `&` hide.
    pub hidden: Hidden,
    /// Where a copy of a pipe goes: -o, -O, and the s command.
    log: Option<File>,
    index: BTreeMap<usize, Vec<u16>>,
    /// The lines that end before each block, as far as they are counted.
    lines: Vec<usize>,
    pub len: usize,
    pub pipe: bool,
    pub eof: bool,
    /// Whether `update` found something new that the screen does not show yet.
    pub fresh: bool,
}

impl Source {
    /// Text of our own, as a pipe that has ended.
    pub fn text_of(text: &[u8], opt: &Options) -> io::Result<Self> {
        let input = InputFile {
            file: File::open("/dev/null")?,
            child: None,
            choice: None,
            start: Vec::new(),
            closer: None,
        };
        let mut src = Self::new(input, opt)?;
        src.data = text.to_vec();
        src.len = text.len();
        src.pipe_limit = usize::MAX;
        src.eof = true;
        Ok(src)
    }

    /// Take over options that changed while the file is open.
    pub fn adapt(&mut self, opt: &Options) {
        self.pipe_limit = if opt.bounded {
            opt.memory()
        } else {
            usize::MAX
        };
        self.trim_cr = opt.cr.unwrap_or(opt.special) == Processing::Normal;
    }

    /// Forget what was read from a file, and read it again.
    pub fn reload(&mut self) {
        if !self.pipe {
            self.index.clear();
            self.lines.truncate(1);
            self.hidden.clear();
            self.base = usize::MAX;
            self.total = None;
        }
    }

    /// Whether nothing more can come behind the last line.
    pub fn finished(&mut self) -> io::Result<bool> {
        if self.eof || self.len == 0 {
            return Ok(self.eof);
        }
        self.finished_line()
    }
    /// Whether the last line ends, in a text that is not empty.
    pub fn finished_line(&mut self) -> io::Result<bool> {
        let base = (self.len - 1) / self.block_size * self.block_size;
        Ok(self.block(base)?.last() == Some(&b'\n'))
    }

    /// Write a copy of the input to `log` from now on, and what came before.
    pub fn keep_log(&mut self, mut log: File) -> io::Result<()> {
        self.copy(0, self.len, &mut log)?;
        self.log = Some(log);
        Ok(())
    }
    pub fn has_log(&self) -> bool {
        self.log.is_some()
    }
    pub fn end_log(&mut self) {
        self.log = None
    }

    /// Write a part of the text as it is. The file can have become shorter since
    /// the end was chosen.
    pub fn copy(&mut self, mut at: usize, end: usize, out: &mut impl Write) -> io::Result<()> {
        let end = end.min(self.len);
        while at < end {
            let base = at / self.block_size * self.block_size;
            let block = self.block(base)?;
            let stop = (end - base).min(block.len());
            out.write_all(&block[at - base..stop])?;
            at = base + stop;
        }
        Ok(())
    }

    /// What to say about a preprocessor that failed.
    pub fn trouble(&mut self) -> Option<String> {
        self.eof.then(|| self.input.trouble())?
    }

    pub fn new(mut input: InputFile, opt: &Options) -> io::Result<Self> {
        let meta = input.file.metadata()?;
        // procfs files can report size 0 and still supply data on read.
        let pipe = !meta.is_file() || meta.len() == 0;
        let origin = if pipe {
            0
        } else {
            input.file.stream_position()? as usize
        };
        Ok(Self {
            input,
            origin,
            block_size: BLOCK.min(opt.memory()),
            pipe_limit: if opt.bounded {
                opt.memory()
            } else {
                usize::MAX
            },
            discarded: 0,
            trim_cr: opt.cr.unwrap_or(opt.special) == Processing::Normal,
            total: None,
            hidden: Hidden::default(),
            log: None,
            data: Vec::new(),
            base: usize::MAX,
            index: BTreeMap::new(),
            lines: vec![0],
            len: if pipe {
                0
            } else {
                (meta.len() as usize).saturating_sub(origin)
            },
            pipe,
            eof: !pipe,
            fresh: false,
        })
    }

    pub fn rotated(&self, name: &OsStr) -> bool {
        if name == "-" || self.input.child.is_some() {
            return false;
        }
        match (self.input.file.metadata(), std::fs::metadata(name)) {
            (Ok(old), Ok(new)) => old.ino() != new.ino() || old.dev() != new.dev(),
            _ => false,
        }
    }

    pub fn line(&mut self, mut at: usize, count: usize) -> io::Result<usize> {
        for _ in 0..count {
            if at >= self.len {
                break;
            }
            at = self.next(at, false)?;
        }
        Ok(at)
    }

    /// The start of a line at `at`, or else of the one behind it, as far as that is there.
    pub fn line_from(&mut self, at: usize) -> io::Result<usize> {
        if self.prev(at + 1, false)? == at {
            Ok(at)
        } else {
            self.next(at, false)
        }
    }

    pub fn count_lines(&mut self) -> io::Result<()> {
        if self.total.is_none() && self.eof {
            // The end has the number of the line that could come next.
            let next = self.number(self.len)?;
            let open = self.len > 0 && !self.finished_line()?;
            self.total = next.map(|n| n - 1 + usize::from(open));
        }
        Ok(())
    }

    /// Wait for a moment, or until a pipe has sent something.
    pub fn pause(&mut self, limit: Duration) -> io::Result<()> {
        match bu_sys::screen::poll_input(Some(self.input.file.as_fd()), limit) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
            _ => Ok(()),
        }
    }

    /// Read at most one available block per event turn. A slow writer
    /// cannot delay terminal input, and EOF is distinct from no data yet.
    pub fn update(&mut self) -> io::Result<bool> {
        // An empty regular file initially looks like a size-less proc file.
        // Once it grows, switch back to indexed reads without losing data.
        if self.pipe && self.eof && self.len == 0 {
            let meta = self.input.file.metadata()?;
            if meta.is_file() && meta.len() > 0 {
                self.pipe = false;
            }
        }
        if !self.pipe {
            let len = (self.input.file.metadata()?.len() as usize).saturating_sub(self.origin);
            if self.len == len {
                return Ok(false);
            }
            if len < self.len {
                self.index.clear();
                self.lines.truncate(1);
                self.hidden.clear();
            } else {
                self.index
                    .remove(&(self.len / self.block_size * self.block_size));
                self.lines.truncate(self.len / self.block_size + 1);
            }
            self.base = usize::MAX;
            self.len = len;
            self.total = None;
            return Ok(true);
        }
        if self.eof {
            return Ok(false);
        }
        if self.input.start.is_empty() && !bu_sys::screen::pager_ready(self.input.file.as_fd())? {
            return Ok(false);
        }
        let mut buf = [0; BLOCK];
        let n = self.input.read(&mut buf[..self.block_size])?;
        self.eof = n == 0;
        self.index
            .remove(&(self.len / self.block_size * self.block_size));
        self.lines.truncate(self.len / self.block_size + 1);
        self.data.extend_from_slice(&buf[..n]);
        self.len += n;
        if let Some(log) = &mut self.log {
            log.write_all(&buf[..n])?;
        }
        if self.data.len() > self.pipe_limit {
            // Evict whole blocks. Preserve logical offsets for backward
            // navigation and use the less(1) -B placeholder for lost data.
            let over = self.data.len() - self.pipe_limit;
            // A limit that became smaller than a block does not take the newest text.
            let blocks = if self.pipe_limit < self.block_size {
                over / self.block_size
            } else {
                over.div_ceil(self.block_size)
            };
            let drop = blocks * self.block_size;
            self.data.drain(..drop);
            self.discarded += drop;
            self.index.retain(|&base, _| base >= self.discarded);
        }
        Ok(true)
    }

    /// The block at `base`, which has nothing in it behind the end. A place can lie
    /// there when a file has become shorter.
    fn block(&mut self, base: usize) -> io::Result<&[u8]> {
        if base >= self.len {
            return Ok(&[]);
        }
        let size = (self.len - base).min(self.block_size);
        if self.pipe {
            if base < self.discarded {
                return Ok(&[b'?'; BLOCK][..size]);
            }
            let offset = base - self.discarded;
            return Ok(&self.data[offset..offset + size]);
        }
        if self.base != base {
            self.input
                .file
                .seek(SeekFrom::Start((self.origin + base) as u64))?;
            self.data.resize(size, 0);
            self.input.file.read_exact(&mut self.data)?;
            self.base = base;
        }
        Ok(&self.data)
    }

    fn offsets(&mut self, base: usize) -> io::Result<&[u16]> {
        if base >= self.len {
            return Ok(&[]);
        }
        if !self.index.contains_key(&base) {
            let offsets = self
                .block(base)?
                .iter()
                .enumerate()
                .filter_map(|(i, &b)| (b == b'\n').then_some(i as u16))
                .collect();
            self.index.insert(base, offsets);
        }
        Ok(&self.index[&base])
    }

    // Limit a display fragment even when a sparse hole contains no LF.
    // Searching and skipping a chopped line request its full extent.
    pub fn next(&mut self, start: usize, bounded: bool) -> io::Result<usize> {
        let stop = if bounded {
            self.len.min(start.saturating_add(2 * BLOCK))
        } else {
            self.len
        };
        let mut pos = start;
        while pos < stop {
            let base = pos / self.block_size * self.block_size;
            let nl = self.offsets(base)?;
            if let Some(&i) = nl.get(nl.partition_point(|&i| base + (i as usize) < pos)) {
                return Ok(stop.min(base + i as usize + 1));
            }
            pos = base + self.block_size;
        }
        Ok(stop)
    }

    pub fn prev(&mut self, end: usize, bounded: bool) -> io::Result<usize> {
        let stop = if bounded {
            end.saturating_sub(2 * BLOCK)
        } else {
            0
        };
        let mut pos = end.saturating_sub(1);
        while pos > stop {
            let base = (pos - 1) / self.block_size * self.block_size;
            let nl = self.offsets(base)?;
            let n = nl.partition_point(|&i| base + (i as usize) < pos);
            if n > 0 {
                return Ok(stop.max(base + nl[n - 1] as usize + 1));
            }
            pos = base;
        }
        Ok(stop)
    }

    pub fn blank_before(&mut self, start: usize) -> io::Result<bool> {
        if start == 0 {
            return Ok(false);
        }
        let previous = self.prev(start, true)?;
        Ok(self.text(previous, start)?.is_empty())
    }

    /// The number of the line at `start`. The first one far into a file takes
    /// reading all that is before it, once, and none is known if that is interrupted.
    pub fn number(&mut self, start: usize) -> io::Result<Option<usize>> {
        let start = start.min(self.len);
        let block = start / self.block_size;
        while self.lines.len() <= block {
            if bu_sys::handlers::guard::stopping() {
                return Ok(None);
            }
            let last = self.lines.len() - 1;
            let base = last * self.block_size;
            // The places of these ends would take memory, and few are looked at.
            let ends = match self.index.get(&base) {
                Some(ends) => ends.len(),
                None => self.block(base)?.iter().filter(|&&c| c == b'\n').count(),
            };
            self.lines.push(self.lines[last] + ends);
        }
        let base = block * self.block_size;
        let mut n = 1 + self.lines[block];
        if base < start {
            n += self
                .offsets(base)?
                .partition_point(|&i| base + (i as usize) < start);
        }
        Ok(Some(n))
    }

    pub fn text(&mut self, mut start: usize, end: usize) -> io::Result<Vec<u8>> {
        let end = end.min(self.len);
        let mut text = Vec::new();
        while start < end {
            let base = start / self.block_size * self.block_size;
            let block = self.block(base)?;
            let stop = (end - base).min(block.len());
            text.extend_from_slice(&block[start - base..stop]);
            start = base + stop;
        }
        if text.last() == Some(&b'\n') {
            text.pop();
            if self.trim_cr && text.last() == Some(&b'\r') {
                text.pop();
            }
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_in_a_command_may_be_in_quotes() {
        let name = "a b'\"$(echo x);*";
        for (place, seen) in [
            ("%s", "[A]"),
            ("'%s'", "[A]"),
            ("\"%s\"", "[A]"),
            ("\"$(printf %%s '%s')\"", "[A]"),
            ("'x %s y' %%", "[x A y][%]"),
        ] {
            let (script, _) = command(format!("printf '[%%s]' {place}").as_bytes()).unwrap();
            let mut shell = Command::new("/bin/sh");
            let out = shell.arg("-c").arg(script).args(["x", name, name]).output();
            let out = String::from_utf8(out.unwrap().stdout).unwrap();
            assert_eq!(out, seen.replace('A', name), "{place}");
        }
    }
}
