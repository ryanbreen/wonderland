//! Records that end at, or start with, a text that is the same everywhere.
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    os::{fd::AsFd, unix::fs::FileExt, unix::fs::MetadataExt},
};

const BLOCK: usize = 64 * 1024;

pub struct Splitter<'a> {
    pub delimiter: &'a [u8],
    pub before: bool,
}

impl Splitter<'_> {
    pub fn run(&self, mut input: File, out: &mut impl Write) -> io::Result<()> {
        if let Some(size) = settled(&input)? {
            if self.blocks(&input, size, out)? {
                // A duplicate shares its place with the standard input.
                input.seek(SeekFrom::End(0))?;
                return Ok(());
            }
        }
        let mut data = Vec::new();
        input.read_to_end(&mut data)?;
        let end = self.records(&data, &mut data.len().clone(), data.len(), out)?;
        out.write_all(&data[..end])
    }

    /// Write the records whose delimiter starts before `limit`, and return the end of
    /// what is left. The delimiters do not overlap, so each one lowers the limit.
    fn records(
        &self,
        data: &[u8],
        limit: &mut usize,
        mut end: usize,
        out: &mut impl Write,
    ) -> io::Result<usize> {
        let [head @ .., last] = self.delimiter else {
            return Ok(end);
        };
        let mut search = *limit;
        while let Some(at) = bu_bytes::find_last_byte(&data[..search], *last) {
            if !data[..at].ends_with(head) {
                search = at;
                continue;
            }
            let pos = at - head.len();
            let start = if self.before { pos } else { at + 1 };
            out.write_all(&data[start..end])?;
            end = start;
            *limit = pos;
            search = pos;
        }
        Ok(end)
    }

    /// Go over a file from its end. Only the record that is not whole yet stays in memory.
    /// False says that the file has less than its size, and that nothing is written.
    fn blocks(&self, input: &File, size: u64, out: &mut impl Write) -> io::Result<bool> {
        let mut room = vec![0; 2 * BLOCK];
        // What is read of the file is room[first..end], and starts at `at` in the file.
        let (mut first, mut end, mut at) = (room.len(), room.len(), size);
        let mut limit = end;
        while at > 0 {
            let count = at.min(BLOCK as u64) as usize;
            if first < count {
                let held = end - first;
                let mut larger = room.len();
                while larger < held + count {
                    larger *= 2;
                }
                let shift = if larger > room.len() {
                    let mut new = vec![0; larger];
                    new[larger - held..].copy_from_slice(&room[first..end]);
                    room = new;
                    larger - end
                } else {
                    room.copy_within(first..end, larger - held);
                    larger - end
                };
                (first, end, limit) = (first + shift, end + shift, limit + shift);
            }
            first -= count;
            at -= count as u64;
            if let Err(e) = input.read_exact_at(&mut room[first..first + count], at) {
                let start = at + count as u64 == size;
                if e.kind() == io::ErrorKind::UnexpectedEof && start {
                    return Ok(false);
                }
                return Err(e);
            }
            // A delimiter that starts in this block can end in the text after it.
            let stop = (first + count + self.delimiter.len() - 1).min(limit);
            let mut here = stop - first;
            let left = self.records(&room[first..], &mut here, end - first, out)?;
            // One at the very end writes nothing, and the next may not overlap it either.
            if first + here < stop {
                limit = first + here;
            }
            end = first + left;
        }
        out.write_all(&room[first..end])?;
        Ok(true)
    }
}

/// The size of a file that nobody writes to on our behalf while it is read. The output
/// may be the same file.
fn settled(input: &File) -> io::Result<Option<u64>> {
    let info = input.metadata()?;
    if !info.is_file() || info.len() == 0 {
        return Ok(None);
    }
    let output = File::from(io::stdout().as_fd().try_clone_to_owned()?).metadata();
    let same = output.is_ok_and(|out| (out.dev(), out.ino()) == (info.dev(), info.ino()));
    Ok((!same).then_some(info.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_give_what_a_plain_search_does() {
        let path = std::env::temp_dir().join(format!("tac-blocks-{}", std::process::id()));
        // Lines of many lengths, and one that is longer than the first room.
        let mut data = Vec::new();
        let mut state = 7u32;
        for i in 0..20_000 {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let length = if i == 9_000 {
                5 * BLOCK
            } else {
                (state >> 16) as usize % 40
            };
            data.extend((0..length).map(|n| b"abca"[n % 4]));
            data.extend_from_slice(if i % 3 == 0 { b"\n\n\n" } else { b"\n" });
        }
        for delimiter in [&b"\n"[..], b"\n\n", b"ca", b"abcaabca", b"aa", b"none"] {
            for before in [false, true] {
                for len in [0, 1, BLOCK, BLOCK + 1, 2 * BLOCK + 7, data.len()] {
                    let data = &data[..len];
                    let mut plain = Vec::new();
                    let (mut end, mut limit) = (len, len);
                    let windows = |limit| data[..limit].windows(delimiter.len());
                    while let Some(pos) = windows(limit).rposition(|w| w == delimiter) {
                        let start = if before { pos } else { pos + delimiter.len() };
                        plain.extend_from_slice(&data[start..end]);
                        (end, limit) = (start, pos);
                    }
                    plain.extend_from_slice(&data[..end]);
                    std::fs::write(&path, data).unwrap();
                    let file = File::open(&path).unwrap();
                    let splitter = Splitter { delimiter, before };
                    let mut out = Vec::new();
                    assert!(splitter.blocks(&file, len as u64, &mut out).unwrap());
                    assert!(out == plain, "{delimiter:?} {before} {len}");
                }
            }
        }
        // Delimiters that overlap, over the end of a block. The one at the end writes nothing.
        let mut data = vec![b'a'; BLOCK + 10];
        data[0] = b'x';
        std::fs::write(&path, &data).unwrap();
        let splitter = Splitter {
            delimiter: &data[1000..BLOCK],
            before: false,
        };
        let file = File::open(&path).unwrap();
        let mut out = Vec::new();
        assert!(splitter.blocks(&file, data.len() as u64, &mut out).unwrap());
        assert!(out == data);
        // A file of /sys has less than its size.
        std::fs::write(&path, b"a\nb\n").unwrap();
        let splitter = Splitter {
            delimiter: b"\n",
            before: false,
        };
        let file = File::open(&path).unwrap();
        assert!(!splitter.blocks(&file, 4096, &mut Vec::new()).unwrap());
        std::fs::remove_file(path).unwrap();
    }
}
