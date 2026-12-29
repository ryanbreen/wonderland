//! The recordings of `reference/relay.py`.
use crate::wire::{Reader, Result, Source};

#[derive(Debug, Clone, Default)]
pub struct Recording {
    /// The arguments of the server, without its name.
    pub args: Vec<Vec<u8>>,
    /// Every piece in its order: whether the client wrote it, when in microseconds, and the bytes.
    pub pieces: Vec<(bool, u32, Vec<u8>)>,
}
impl Recording {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        let mut r = Reader::new(bytes);
        let line = |r: &mut Reader<'_>| -> Result<Vec<u8>> {
            let Some(end) = r.rest().iter().position(|b| *b == b'\n') else {
                return r.fault("a line without an end");
            };
            Ok(r.take(end + 1)?[..end].to_vec())
        };
        if line(&mut r)? != b"rsync recording 1" {
            return r.fault("this is not a recording");
        }
        let mut it = Self::default();
        loop {
            let text = line(&mut r)?;
            match text.strip_prefix(b"arg ") {
                Some(word) => it.args.push(unquote(word)),
                None if text.is_empty() => break,
                None => return r.fault("a line that is not known"),
            }
        }
        while r.left() > 0 {
            let client = match r.byte()? {
                b'>' => true,
                b'<' => false,
                _ => return r.fault("a piece of no direction"),
            };
            let (time, size) = (r.int()?.cast_unsigned(), r.count()?);
            it.pieces.push((client, time, r.take(size)?.to_vec()));
        }
        Ok(it)
    }
    /// All that one side wrote.
    pub fn side(&self, client: bool) -> Vec<u8> {
        self.pieces.iter().filter(|piece| piece.0 == client).flat_map(|piece| &piece.2).copied().collect()
    }
}

fn unquote(word: &[u8]) -> Vec<u8> {
    let digit = |i: usize| word.get(i).and_then(|b| char::from(*b).to_digit(16));
    let (mut out, mut i) = (Vec::new(), 0);
    while i < word.len() {
        match (word[i], digit(i + 1), digit(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high << 4 | low) as u8);
                i += 3;
            }
            (byte, ..) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    out
}
