//! The compiled files of a locale, one for each category: a magic number, a
//! count, the offset of each element, and the elements.
use std::fmt;
use std::ops::Range;

/// The categories, in the order that locale(1) names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Category {
    pub name: &'static str,
    pub magic: u32,
}

pub const CATEGORIES: [Category; 12] = [
    Category::new("LC_CTYPE", 0x2009_0720),
    Category::new("LC_NUMERIC", 0x2003_1114),
    Category::new("LC_TIME", 0x2003_1117),
    Category::new("LC_COLLATE", 0x2005_1017),
    Category::new("LC_MONETARY", 0x2003_1111),
    Category::new("LC_MESSAGES", 0x2003_1110),
    Category::new("LC_PAPER", 0x2003_1112),
    Category::new("LC_NAME", 0x2003_111d),
    Category::new("LC_ADDRESS", 0x2003_111c),
    Category::new("LC_TELEPHONE", 0x2003_111f),
    Category::new("LC_MEASUREMENT", 0x2003_111e),
    Category::new("LC_IDENTIFICATION", 0x2003_1119),
];

impl Category {
    const fn new(name: &'static str, magic: u32) -> Self {
        Self { name, magic }
    }
    pub fn named(name: &[u8]) -> Option<Self> {
        CATEGORIES.into_iter().find(|c| c.name.as_bytes() == name)
    }
    /// The file of the category in the directory of a locale.
    pub fn file(self) -> &'static str {
        match self.name {
            "LC_MESSAGES" => "LC_MESSAGES/SYS_LC_MESSAGES",
            name => name,
        }
    }
}

#[derive(Debug)]
pub struct Invalid;
impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid locale data")
    }
}
impl std::error::Error for Invalid {}

/// Whether a file is in the byte order that does not match its start, and
/// its magic number in the order that does.
pub fn magic(data: &[u8]) -> Option<(u32, bool)> {
    let word = *data.first_chunk::<4>()?;
    let known = |n: u32| CATEGORIES.iter().any(|c| c.magic == n);
    [
        (u32::from_le_bytes(word), false),
        (u32::from_be_bytes(word), true),
    ]
    .into_iter()
    .find(|&(n, _)| known(n))
}

/// A compiled category.
#[derive(Clone, Debug)]
pub struct File {
    data: Vec<u8>,
    offsets: Vec<usize>,
    pub big: bool,
}

impl File {
    pub fn parse(category: Category, data: Vec<u8>) -> Result<Self, Invalid> {
        let (found, big) = magic(&data).ok_or(Invalid)?;
        if found != category.magic {
            return Err(Invalid);
        }
        let word = |at: usize| -> Option<usize> {
            let bytes = *data.get(at..)?.first_chunk::<4>()?;
            Some(order(bytes, big) as usize)
        };
        let count = word(4).ok_or(Invalid)?;
        // Each element has an offset of four bytes.
        if count > data.len() / 4 {
            return Err(Invalid);
        }
        let mut offsets = Vec::with_capacity(count);
        for n in 0..count {
            let offset = word(8 + 4 * n).ok_or(Invalid)?;
            if offset > data.len() {
                return Err(Invalid);
            }
            offsets.push(offset);
        }
        Ok(Self { data, offsets, big })
    }

    /// Read of LC_COLLATE, which has two megabytes, only some elements and the name
    /// of the character set. `read` gives so many bytes from a place.
    pub(crate) fn part(
        category: Category,
        size: u32,
        used: Range<usize>,
        read: impl Fn(u32, u32) -> Option<Vec<u8>>,
    ) -> Option<Self> {
        const COUNT: usize = 19;
        const NAME: u32 = 64;
        let head = read(0, 8 + 4 * COUNT as u32)?;
        let big = magic(&head)
            .filter(|&(found, _)| found == category.magic)?
            .1;
        let words = head.as_chunks::<4>().0.iter().map(|&b| order(b, big));
        let offsets: Vec<u32> = words.skip(2).collect();
        let is_rising = offsets.is_sorted() && offsets.last().is_some_and(|&last| last <= size);
        if order(*head[4..].first_chunk()?, big) as usize != COUNT || !is_rising {
            return None;
        }
        let (start, end) = (offsets[used.start], offsets[used.end]);
        let mut data = read(start, end - start)?;
        let name = data.len();
        let codeset = offsets[COUNT - 1];
        data.extend(read(codeset, NAME.min(size - codeset))?);
        // The other elements are empty here.
        let mut places = vec![data.len(); COUNT];
        for (place, &at) in places[used.clone()].iter_mut().zip(&offsets[used]) {
            *place = (at - start) as usize;
        }
        places[COUNT - 1] = name;
        Some(Self {
            data,
            offsets: places,
            big,
        })
    }

    /// An element and all that follows it, or nothing in a file without it.
    #[inline]
    pub fn from(&self, element: usize) -> &[u8] {
        self.offsets
            .get(element)
            .map_or(&[], |&at| &self.data[at..])
    }
    /// The string that an element starts with.
    pub fn string(&self, element: usize) -> &[u8] {
        string(self.from(element))
    }
    /// As many strings as asked, one after the other.
    pub fn strings(&self, element: usize, count: usize) -> Vec<&[u8]> {
        let mut rest = self.from(element);
        let mut out = Vec::new();
        for _ in 0..count {
            let s = string(rest);
            out.push(s);
            rest = rest.get(s.len() + 1..).unwrap_or(&[]);
        }
        out
    }
    pub fn byte(&self, element: usize) -> u8 {
        self.from(element).first().copied().unwrap_or(0)
    }
    pub fn word(&self, element: usize) -> u32 {
        self.words(element).next().unwrap_or(0)
    }
    /// The number that four bytes of the file are.
    #[inline]
    pub fn order(&self, bytes: [u8; 4]) -> u32 {
        order(bytes, self.big)
    }
    #[inline]
    pub fn word_at(&self, element: usize, index: usize) -> Option<u32> {
        let words = self.from(element).as_chunks::<4>().0;
        words.get(index).map(|&b| order(b, self.big))
    }
    pub fn words(&self, element: usize) -> impl Iterator<Item = u32> + '_ {
        let big = self.big;
        self.from(element)
            .as_chunks::<4>()
            .0
            .iter()
            .map(move |&b| order(b, big))
    }
}

/// A number in this order of its bytes.
pub(crate) fn order(bytes: [u8; 4], big: bool) -> u32 {
    if big {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    }
}

/// The bytes before the first NUL.
pub fn string(data: &[u8]) -> &[u8] {
    data.split(|&b| b == 0).next().unwrap_or(&[])
}

/// A category that is being written.
pub struct Builder {
    magic: u32,
    big: bool,
    data: Vec<u8>,
    offsets: Vec<usize>,
}

impl Builder {
    pub fn new(category: Category, big: bool) -> Self {
        Self {
            magic: category.magic,
            big,
            data: Vec::new(),
            offsets: Vec::new(),
        }
    }

    /// Begin an element with these bytes.
    pub fn bytes(&mut self, bytes: &[u8]) {
        self.offsets.push(self.data.len());
        self.data.extend(bytes);
    }
    /// Begin an element that is a string.
    pub fn string(&mut self, bytes: &[u8]) {
        self.bytes(bytes);
        self.data.push(0);
    }
    /// Begin an element of strings that end in an empty one when `list`.
    pub fn strings<S: AsRef<[u8]>>(&mut self, strings: &[S], list: bool) {
        self.bytes(b"");
        for s in strings {
            self.data.extend(s.as_ref());
            self.data.push(0);
        }
        if list {
            self.data.push(0);
        }
    }
    pub fn align(&mut self) {
        self.data.resize(self.data.len().next_multiple_of(4), 0);
    }
    /// Begin an element of words, on a boundary of four bytes.
    pub fn words(&mut self, words: impl IntoIterator<Item = u32>) {
        self.align();
        self.bytes(b"");
        for word in words {
            self.word(word);
        }
    }
    /// Begin an element that is a wide string.
    pub fn wide(&mut self, text: &[u32]) {
        self.words(text.iter().copied().chain([0]));
    }
    /// Add to the element.
    pub fn word(&mut self, word: u32) {
        self.data.extend(if self.big {
            word.to_be_bytes()
        } else {
            word.to_le_bytes()
        });
    }
    pub fn append(&mut self, bytes: &[u8]) {
        self.data.extend(bytes);
    }
    pub fn big(&self) -> bool {
        self.big
    }

    pub fn finish(self) -> Vec<u8> {
        let head = 8 + 4 * self.offsets.len();
        let mut out = Self {
            data: Vec::with_capacity(head + self.data.len()),
            ..self
        };
        let data = self.data;
        out.word(out.magic);
        out.word(out.offsets.len() as u32);
        for at in std::mem::take(&mut out.offsets) {
            out.word((head + at) as u32);
        }
        out.data.extend(data);
        out.data
    }
}
