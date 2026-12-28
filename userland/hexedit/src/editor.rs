//! The file and the edits that are not saved yet. Only the edits and one
//! aligned piece of the file are in memory.
use super::changes::Changes;
use std::{
    fs::{File, Metadata},
    io::{self, Seek, SeekFrom},
    os::unix::fs::{FileExt, FileTypeExt},
};

/// Reads start and end at multiples of this, as raw devices require.
const PIECE: usize = 64 * 1024;
/// A search looks at this many positions before it can be interrupted.
pub(super) const STEP: usize = 1024 * 1024;

pub(super) struct Editor {
    file: File,
    regular: bool,
    /// The length of the file, or the largest offset for a device that does
    /// not report a size.
    saved: u64,
    len: u64,
    /// New bytes by position. Positions past the saved length have one each.
    changes: Changes,
    /// Bytes of the file, where they start, and how many were wanted.
    piece: Vec<u8>,
    start: u64,
    wanted: usize,
    pub(super) pos: u64,
    pub(super) low: bool,
    pub(super) ascii: bool,
}
pub(super) struct Search {
    needle: Vec<u8>,
    reverse: bool,
    at: u64,
}
pub(super) enum Progress {
    Found,
    Missing,
    Unfinished,
}
fn device(meta: &Metadata) -> bool {
    meta.file_type().is_block_device() || meta.file_type().is_char_device()
}
impl Editor {
    /// Check that the first bytes can be read too.
    pub(super) fn new(mut file: File) -> io::Result<Self> {
        let meta = file.metadata()?;
        let regular = meta.is_file();
        let saved = if regular {
            meta.len()
        } else if device(&meta) {
            match file.seek(SeekFrom::End(0)) {
                Ok(0) | Err(_) => i64::MAX as u64,
                Ok(n) => n,
            }
        } else {
            return Err(io::Error::other("expected a regular file or a device"));
        };
        let mut editor = Self {
            file,
            regular,
            saved,
            len: saved,
            changes: Changes::default(),
            piece: Vec::new(),
            start: 0,
            wanted: 0,
            pos: 0,
            low: false,
            ascii: false,
        };
        editor.bytes(0, 1)?;
        Ok(editor)
    }
    pub(super) fn file(&self) -> &File {
        &self.file
    }
    /// The length, unless this is a device that does not report a size.
    pub(super) fn size(&self) -> Option<u64> {
        (self.len != i64::MAX as u64).then_some(self.len)
    }
    pub(super) fn modified(&self) -> bool {
        !self.changes.is_empty()
    }
    pub(super) fn changed(&self, at: u64) -> bool {
        self.changes.contains(at)
    }
    pub(super) fn seek(&mut self, n: u64) {
        self.pos = n.min(self.len);
        self.low = false
    }
    /// Move for an answer to a question. As in the original, a byte that is half typed goes on
    /// with its second digit there.
    pub(super) fn go(&mut self, n: u64) {
        self.pos = n.min(self.len);
    }
    /// Move to another line and stay on the same digit if the file has it.
    pub(super) fn page(&mut self, n: u64) {
        let low = self.low && n < self.len;
        self.seek(n);
        self.low = low
    }
    /// Move down by whole lines, unless the file ends before that, and stay
    /// on the same digit.
    pub(super) fn down(&mut self, n: u64) {
        if self.left_over() >= n {
            self.pos += n
        }
    }
    /// How many bytes there are from the cursor on.
    pub(super) fn left_over(&self) -> u64 {
        self.len - self.pos
    }
    /// Move up by whole lines, unless the file starts after that.
    pub(super) fn up(&mut self, n: u64) {
        self.pos -= if self.pos >= n { n } else { 0 }
    }
    /// Move by one digit, or by one byte in the text.
    pub(super) fn right(&mut self) {
        self.low ^= !self.ascii;
        if self.ascii || !self.low {
            self.pos = (self.pos + 1).min(self.len)
        }
    }
    pub(super) fn left(&mut self) {
        self.low ^= !self.ascii;
        if self.ascii || self.low {
            self.pos = self.pos.saturating_sub(1)
        }
    }
    /// The saved bytes of a range, which must be in the file.
    fn original(&mut self, at: u64, count: usize) -> io::Result<&[u8]> {
        let held = at
            .checked_sub(self.start)
            .is_some_and(|skip| skip + count as u64 <= self.wanted as u64);
        if !held {
            let skip = (at % PIECE as u64) as usize;
            let wanted = (skip + count).next_multiple_of(PIECE);
            let start = at - skip as u64;
            let mut piece = vec![0; wanted];
            let mut filled = 0;
            while filled < wanted {
                let room = &mut piece[filled..];
                match self.file.read_at(room, start + filled as u64) {
                    Ok(0) => break,
                    Ok(n) => filled += n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                    // Show what precedes an unreadable part.
                    Err(_) if filled >= skip + count => break,
                    Err(e) => return Err(e),
                }
            }
            piece.truncate(filled);
            if filled < skip + count {
                if self.regular {
                    return Err(io::Error::other("file length changed"));
                }
                self.saved = self.saved.min(start + filled as u64);
                self.len = self.saved;
                self.pos = self.pos.min(self.len);
            }
            (self.piece, self.start, self.wanted) = (piece, start, wanted);
        }
        let from = ((at - self.start) as usize).min(self.piece.len());
        let to = (from + count).min(self.piece.len());
        Ok(&self.piece[from..to])
    }
    /// The bytes of a range as edited, up to the end.
    pub(super) fn bytes(&mut self, at: u64, count: usize) -> io::Result<Vec<u8>> {
        let within = |len: u64| len.saturating_sub(at).min(count as u64) as usize;
        let mut bytes = match within(self.saved) {
            0 => Vec::new(),
            n => self.original(at, n)?.to_vec(),
        };
        let end = at + within(self.len) as u64;
        for (i, b) in self.changes.range(at, end) {
            match bytes.get_mut((i - at) as usize) {
                Some(byte) => *byte = b,
                None => bytes.push(b),
            }
        }
        Ok(bytes)
    }
    /// Return false at the end of a device, which cannot grow.
    pub(super) fn put(&mut self, b: u8) -> io::Result<bool> {
        if self.pos >= self.saved {
            if !self.regular {
                return Ok(false);
            }
            self.len = self.len.max(self.pos + 1);
        } else if self.original(self.pos, 1)?.first() == Some(&b) {
            self.changes.remove(self.pos);
            return Ok(true);
        }
        self.changes.insert(self.pos, b);
        Ok(true)
    }
    /// Move back, and take back the change there.
    pub(super) fn undo(&mut self) {
        self.seek(self.pos.saturating_sub(u64::from(self.ascii || !self.low)));
        if self.pos + 1 < self.len && self.pos >= self.saved {
            // What was typed after it stays.
            self.changes.insert(self.pos, 0);
        } else if self.pos >= self.saved {
            self.len = self.pos;
            self.changes.remove(self.pos);
        } else {
            self.changes.remove(self.pos);
        }
    }
    pub(super) fn undo_all(&mut self) {
        self.changes.clear();
        self.len = self.saved;
        self.pos = self.pos.min(self.len);
    }
    /// Take these bytes from the cursor on. Return false if a device ends before they do.
    pub(super) fn put_all(&mut self, new: &[u8]) -> io::Result<bool> {
        let end = self.pos + new.len() as u64;
        if end > self.saved && !self.regular {
            return Ok(false);
        }
        // A lack of memory shows here, and not when some of the bytes are changed: the old ones
        // and the pages of the changes take this much.
        drop(room(2 * new.len() + new.len() / 32)?);
        let within = self.saved.saturating_sub(self.pos).min(new.len() as u64);
        let old = self.region(self.pos, within, |editor, at, n| {
            Ok(editor.original(at, n)?.to_vec())
        })?;
        self.changes.put(self.pos, new, &old);
        self.len = self.len.max(end);
        Ok(true)
    }
    /// The bytes of a region as edited.
    pub(super) fn copy(&mut self, at: u64, count: u64) -> io::Result<Vec<u8>> {
        self.region(at, count, Self::bytes)
    }
    /// Read many bytes, and hold the piece that the screen shows.
    fn region(
        &mut self,
        mut at: u64,
        mut count: u64,
        read: impl Fn(&mut Self, u64, usize) -> io::Result<Vec<u8>>,
    ) -> io::Result<Vec<u8>> {
        let mut all = room(count as usize)?;
        let shown = (std::mem::take(&mut self.piece), self.start, self.wanted);
        self.wanted = 0;
        let mut result = Ok(());
        while count > 0 && result.is_ok() {
            let some = count.min(STEP as u64);
            result = read(self, at, some as usize).map(|bytes| all.extend(bytes));
            at += some;
            count -= some;
        }
        (self.piece, self.start, self.wanted) = shown;
        result.map(|()| all)
    }
    /// End the file here, at once. Return false for a device.
    pub(super) fn cut(&mut self) -> io::Result<bool> {
        if !self.regular {
            return Ok(false);
        }
        if self.pos < self.saved {
            if self.file.metadata()?.len() != self.saved {
                return Err(io::Error::other("file length changed"));
            }
            self.file.set_len(self.pos)?;
            self.saved = self.pos;
            self.wanted = 0;
        }
        self.changes.cut(self.pos);
        self.len = self.pos;
        Ok(true)
    }
    /// Keep the original inode, and write only the edited ranges. After an error the file is
    /// as it was, and the edits stay.
    pub(super) fn save(&mut self) -> io::Result<()> {
        if self.changes.is_empty() {
            return Ok(());
        }
        if self.regular {
            let len = self.file.metadata()?.len();
            if len < self.saved || (len > self.saved && self.len > self.saved) {
                return Err(io::Error::other("file length changed"));
            }
        }
        self.wanted = 0;
        let changes = std::mem::take(&mut self.changes);
        let old = self.replaced(&changes);
        self.changes = changes;
        let old = old?;
        self.wanted = 0;
        write(&self.file, &self.changes, &old, self.saved, self.len)?;
        self.saved = self.len;
        self.changes.clear();
        Ok(())
    }
    /// The bytes of the file that the changes replace, one for each. All of them are in memory
    /// before anything is written, so that a lack of memory cannot stop a save halfway.
    fn replaced(&mut self, changes: &Changes) -> io::Result<Vec<u8>> {
        let mut old = room(changes.len())?;
        for (at, _) in changes.range(0, self.saved) {
            let byte = self.original(at, 1)?.first();
            old.push(*byte.ok_or(io::ErrorKind::UnexpectedEof)?);
        }
        Ok(old)
    }
    pub(super) fn search(&self, needle: Vec<u8>, reverse: bool) -> Search {
        // A search backward goes to the last byte of a match, so that the next one
        // finds another.
        let length = needle.len() as u64;
        Search {
            needle,
            reverse,
            at: if reverse {
                (self.pos + 1).saturating_sub(length)
            } else {
                self.pos + 1
            },
        }
    }
    /// Look at the next positions, and move to a match.
    pub(super) fn find(&mut self, search: &mut Search) -> io::Result<Progress> {
        let Some(overlap) = search.needle.len().checked_sub(1) else {
            return Ok(Progress::Missing);
        };
        let (from, count) = if search.reverse {
            let from = search.at.saturating_sub(STEP as u64);
            (from, (search.at - from) as usize)
        } else {
            (search.at, STEP)
        };
        // Keep the piece on the screen, in case this one cannot be read.
        let shown = (std::mem::take(&mut self.piece), self.start, self.wanted);
        self.wanted = 0;
        let bytes = self.bytes(from, count + overlap);
        (self.piece, self.start, self.wanted) = shown;
        let bytes = bytes?;
        let mut windows = bytes.windows(search.needle.len());
        let found = if search.reverse {
            windows.rposition(|s| s == search.needle)
        } else {
            windows.position(|s| s == search.needle)
        };
        if let Some(n) = found {
            let last = if search.reverse { overlap } else { 0 };
            self.go(from + (n + last) as u64);
            return Ok(Progress::Found);
        }
        let last = if search.reverse {
            from == 0
        } else {
            bytes.len() < count + overlap
        };
        search.at = if search.reverse {
            from
        } else {
            from + count as u64
        };
        Ok(if last {
            Progress::Missing
        } else {
            Progress::Unfinished
        })
    }
}
/// Write the changes to a file. What makes it longer comes first, since a full disk shows
/// there. An error puts back the `old` bytes that were replaced, and the length.
fn write(file: &File, changes: &Changes, old: &[u8], saved: u64, len: u64) -> io::Result<()> {
    let mut tried = 0;
    let mut result = runs(changes.range(saved, len), |at, new| {
        file.write_all_at(new, at)
    });
    if result.is_ok() {
        result = runs(changes.range(0, saved), |at, new| {
            tried += new.len();
            file.write_all_at(new, at)
        });
    }
    let Err(error) = result else {
        return Ok(());
    };
    // The same runs again, up to the one that failed.
    let mut rest = &old[..tried];
    let mut back = Ok(());
    let _ = runs(changes.range(0, saved), |at, new| {
        let (bytes, later) = rest.split_at(new.len().min(rest.len()));
        rest = later;
        let result = put_back(file, at, bytes);
        back = std::mem::replace(&mut back, Ok(())).and(result);
        Ok(())
    });
    if len > saved {
        back = back.and(file.set_len(saved));
    }
    Err(failure(error, back))
}
/// An empty vector for this many bytes, or an error where the memory does not have them.
pub(super) fn room(count: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(count)
        .map_err(|_| io::ErrorKind::OutOfMemory)?;
    Ok(bytes)
}
/// The error of a write, and whether what it left could be put right.
pub(super) fn failure(error: io::Error, back: io::Result<()>) -> io::Error {
    if back.is_ok() {
        return error;
    }
    let error = bu_diag::file_error(&error);
    io::Error::other(format!("{error}, and the old bytes could not be put back"))
}
/// Write old bytes again. Where that is no more possible than the new ones were, they may still
/// be there.
pub(super) fn put_back(file: &File, at: u64, old: &[u8]) -> io::Result<()> {
    let mut now = [0; 4096];
    for (n, part) in old.chunks(now.len()).enumerate() {
        let at = at + (n * now.len()) as u64;
        if let Err(error) = file.write_all_at(part, at) {
            let now = &mut now[..part.len()];
            file.read_exact_at(now, at)?;
            if now != part {
                return Err(error);
            }
        }
    }
    Ok(())
}
/// Call `each` with the bytes that follow one another, at most a piece at a time.
fn runs(
    changes: impl Iterator<Item = (u64, u8)>,
    mut each: impl FnMut(u64, &[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut run = Vec::with_capacity(PIECE);
    let mut next = 0;
    for (at, b) in changes {
        if !run.is_empty() && (at != next || run.len() == PIECE) {
            each(next - run.len() as u64, &run)?;
            run.clear();
        }
        run.push(b);
        next = at + 1;
    }
    if run.is_empty() {
        return Ok(());
    }
    each(next - run.len() as u64, &run)
}
