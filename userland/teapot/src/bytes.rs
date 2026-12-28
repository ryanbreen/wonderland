//! The bytes of a box of a film. Whoever made the file chose them, so each answer here is None where
//! the bytes end too early. Nothing else can look into them, by an index or a range, so that no box,
//! however short or wrong, can stop a worker.

#[derive(Clone, Copy)]
pub struct Bytes<'b>(&'b [u8]);

impl<'b> Bytes<'b> {
    pub fn new(bytes: &'b [u8]) -> Self {
        Self(bytes)
    }
    pub fn size(self) -> u64 {
        self.0.len() as u64
    }
    fn array<const N: usize>(self, at: usize) -> Option<[u8; N]> {
        self.0.get(at..)?.first_chunk().copied()
    }
    pub fn byte(self, at: usize) -> Option<u8> {
        self.0.get(at).copied()
    }
    pub fn name(self, at: usize) -> Option<[u8; 4]> {
        self.array(at)
    }
    pub fn word(self, at: usize) -> Option<u64> {
        Some(u32::from_be_bytes(self.array(at)?).into())
    }
    pub fn long(self, at: usize) -> Option<u64> {
        self.array(at).map(u64::from_be_bytes)
    }
    /// What is in front of a place, and what begins there.
    pub fn split(self, at: u64) -> Option<(Self, Self)> {
        let (front, rest) = self.0.split_at_checked(usize::try_from(at).ok()?)?;
        Some((Self(front), Self(rest)))
    }
    /// The rows of a table, whose number is at this place, in front of them.
    pub fn rows<const N: usize>(self, at: usize) -> Option<Vec<[u32; N]>> {
        let count = usize::try_from(self.word(at)?).ok()?;
        let rows = self.0.get(at..)?.get(4..)?;
        let rows = rows.get(..count.checked_mul(4 * N)?)?;
        let row = |row: &[u8]| {
            let words = &mut row.as_chunks().0.iter();
            [(); N].map(|()| words.next().map_or(0, |word| u32::from_be_bytes(*word)))
        };
        Some(rows.chunks_exact(4 * N).map(row).collect())
    }
    /// All of them, to be written as they are.
    pub fn all(self) -> &'b [u8] {
        self.0
    }
}
