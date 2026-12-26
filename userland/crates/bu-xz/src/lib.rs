//! Streaming LZMA, LZMA2, and XZ. See README.md for the format documents.
#![forbid(unsafe_code)]
use std::io::{self, Read, Write};
mod container;
mod decoder;
mod encoder;
mod filter;
mod model;
mod pool;
pub use container::{inspect, list, Listing};
pub use decoder::check_format;
pub use filter::{Branch, Filter};

pub const MIB: usize = 1 << 20;
#[derive(Debug)]
pub struct MemoryNeeded(pub usize);
impl std::fmt::Display for MemoryNeeded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Memory usage limit reached")
    }
}
impl std::error::Error for MemoryNeeded {}
pub(crate) const MAGIC: &[u8; 6] = b"\xfd7zXZ\0";
pub(crate) const BAD: &str = "Compressed data is corrupt";
pub(crate) const FORMAT: &str = "File format not recognized";
pub(crate) const EOF: &str = "Unexpected end of input";
pub(crate) const UNSUPPORTED: &str = "Unsupported options";
pub(crate) fn error(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
#[inline]
pub(crate) fn require(ok: bool) -> io::Result<()> {
    if ok {
        Ok(())
    } else {
        Err(error(BAD))
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Format {
    Auto,
    Xz,
    Lzma,
    Lzip,
    Raw,
}

/// xz(1), custom compressor filter chains. Use 0 for preset tuning.
#[derive(Default, Clone, Copy)]
pub struct Search {
    pub dict: usize,
    pub depth: usize,
    pub nice: usize,
    pub fast: Option<bool>,
    pub finder: Option<FinderKind>,
}
#[derive(Clone, Copy)]
pub enum FinderKind {
    Hc3,
    Hc4,
    Bt2,
    Bt3,
    Bt4,
}

#[derive(Clone, Copy)]
pub struct Options {
    pub format: Format,
    pub level: u8,
    pub extreme: bool,
    pub threads: usize,
    pub threaded_one: bool,
    /// Bytes. Zero selects unlimited decoding and a 256 MiB budget for workers.
    pub memory: usize,
    pub check: u8,
    pub ignore_check: bool,
    pub single: bool,
    pub lzma1: bool,
    pub prop: u8,
    /// What comes before LZMA in the chain, in the order of the encoder.
    pub filters: [Option<Filter>; 3],
    pub search: Search,
    pub block_size: usize,
    pub passthrough: bool,
    pub mt_memory: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            format: Format::Auto,
            level: 6,
            extreme: false,
            threads: 0,
            threaded_one: false,
            memory: 0,
            check: 4, // CRC64, xz(1)
            ignore_check: false,
            single: false,
            lzma1: false,
            prop: model::DEFAULT_PROP,
            filters: [None; 3],
            search: Search::default(),
            block_size: 0,
            passthrough: false,
            mt_memory: 0,
        }
    }
}
impl Options {
    fn check_filters(self) -> io::Result<()> {
        self.filters
            .into_iter()
            .flatten()
            .try_for_each(|f| f.check().map(|_| ()))
    }
    // xz(1), preset tables (dictionary log2 and approximate single-worker MiB).
    pub fn dict(self) -> usize {
        if self.search.dict != 0 {
            return self.search.dict;
        }
        1 << [18, 20, 21, 22, 22, 23, 23, 24, 25, 26][self.level as usize]
    }
    fn block(self) -> usize {
        if self.block_size != 0 {
            self.block_size
        } else if !self.threaded() {
            usize::MAX
        } else {
            (3 * self.dict()).max(MIB)
        }
    }
    /// What the preset and the chain options come to, for messages: whether the
    /// mode is fast, the nice length, the match finder, and the depth. The
    /// presets' values are those that the reference's -vv names.
    pub fn settings(self) -> (bool, usize, FinderKind, usize) {
        use FinderKind::{Bt4, Hc3, Hc4};
        let (fast, nice, finder, depth) = match (self.level, self.extreme) {
            (3 | 5, true) => (false, 192, Bt4, 0),
            (_, true) => (false, 273, Bt4, 512),
            (0, _) => (true, 128, Hc3, 4),
            (1, _) => (true, 128, Hc4, 8),
            (2, _) => (true, 273, Hc4, 24),
            (3, _) => (true, 273, Hc4, 48),
            (4, _) => (false, 16, Bt4, 0),
            (5, _) => (false, 32, Bt4, 0),
            _ => (false, 64, Bt4, 0),
        };
        let or = |given, preset| if given == 0 { preset } else { given };
        (
            self.search.fast.unwrap_or(fast),
            or(self.search.nice, nice),
            self.search.finder.unwrap_or(finder),
            or(self.search.depth, depth),
        )
    }
    /// The memory that xz(1) says a match finder takes: the window, the chains
    /// or trees, and a hash table with a power of two of entries. The parts
    /// that do not grow are measured from the reference's messages.
    pub fn encoder_memory(self) -> usize {
        use FinderKind::{Bt2, Bt4, Hc3, Hc4};
        let dict = self.dict();
        let finder = self.settings().2;
        let nodes = if matches!(finder, Hc3 | Hc4) { 4 } else { 8 };
        let long = matches!(finder, Bt4 | Hc4);
        let entries = (dict / 2).next_power_of_two();
        let hash = match entries {
            _ if matches!(finder, Bt2) => 1 << 16,
            n if n <= 1 << 24 => n.max(1 << 16),
            n if long => n / 2,
            _ => 1 << 24,
        };
        let short = if long { 1 << 18 } else { 0 };
        dict * nodes + hash * 4 + dict / 2 * 3 + short + MIB * 85 / 100
    }
    pub fn threaded(self) -> bool {
        self.threads != 1 || self.threaded_one
    }
    pub fn worker_memory(self) -> usize {
        let block = if self.threaded() { self.block() } else { 0 };
        self.encoder_memory()
            .saturating_add(block.saturating_mul(3))
    }
    /// The threads that -T asks for, with one for each processor by default.
    pub fn requested(self) -> usize {
        if self.threads == 0 {
            processors()
        } else {
            self.threads
        }
    }
    fn workers(self) -> usize {
        let budget = if self.memory == 0 {
            256 * MIB
        } else {
            self.memory
        };
        self.requested()
            .min(processors())
            .min(budget / self.worker_memory())
            .max(1)
    }
}

/// How many processors there are. To ask takes some files of the system, so that is done once.
pub fn processors() -> usize {
    static ALL: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ALL.get_or_init(|| std::thread::available_parallelism().map_or(1, usize::from))
}

/// Counts input bytes and expanded bytes, including copies within a match.
pub struct Meter {
    pub steps: u64,
    limit: u64,
}
impl Default for Meter {
    fn default() -> Self {
        Self::new(u64::MAX)
    }
}
impl Meter {
    pub fn new(limit: u64) -> Self {
        Self { steps: 0, limit }
    }
    #[inline]
    fn charge(&mut self, n: usize) -> io::Result<()> {
        self.steps = self.steps.saturating_add(n as u64);
        if self.steps > self.limit {
            Err(error("Decoder step limit exceeded"))
        } else {
            Ok(())
        }
    }
}
/// Refuse options that `decode` cannot take. A caller that replaces a file asks
/// before it removes the old one.
pub fn check_decode(opt: Options) -> io::Result<()> {
    if opt.level > 9 || opt.search.dict > u32::MAX as usize {
        return Err(error(UNSUPPORTED));
    }
    opt.check_filters()
}
pub fn decode(
    input: impl Read,
    output: impl Write,
    opt: Options,
    meter: &mut Meter,
) -> io::Result<()> {
    unpack(input, output, opt, meter).map(drop)
}
/// Expand one stream, and return what was read of the input behind it.
pub fn decode_first(
    input: impl Read,
    output: impl Write,
    opt: Options,
    meter: &mut Meter,
) -> io::Result<Vec<u8>> {
    let single = true;
    unpack(input, output, Options { single, ..opt }, meter)
}
fn unpack(
    mut input: impl Read,
    mut output: impl Write,
    mut opt: Options,
    meter: &mut Meter,
) -> io::Result<Vec<u8>> {
    check_decode(opt)?;
    // Resolve the default before legacy LZMA charges its probability tables.
    if opt.memory == 0 {
        opt.memory = usize::MAX;
    }
    // Keep the buffered decoder in this speed-optimized crate even for
    // callers built for size. Only buffer refills and writes need dispatch.
    decoder::read(&mut input, &mut output, opt, meter)
}
pub fn encode(input: impl Read, output: impl Write, opt: Options) -> io::Result<()> {
    encode_blocks(input, output, opt, &[])
}
/// Refuse options that `encode_blocks` cannot take, as `check_decode` does.
pub fn check_encode(opt: Options, blocks: &[(usize, Options)]) -> io::Result<()> {
    // The format and the check are those of the whole file.
    if opt.format == Format::Lzip || !matches!(opt.check, 0 | 1 | 4 | 10) {
        return Err(error(UNSUPPORTED));
    }
    let one = blocks.is_empty().then_some(opt);
    for opt in blocks.iter().map(|b| b.1).chain(one) {
        if opt.level > 9
            || !(4096..=1536 * MIB).contains(&opt.dict())
            || opt.search.nice > model::MAX_LEN
            || opt.search.nice == 1
        {
            return Err(error(UNSUPPORTED));
        }
        opt.check_filters()?;
    }
    Ok(())
}
/// Each entry gives a block interval, and the options that have its filters.
/// Repeat the last, with 0 meaning EOF.
pub fn encode_blocks(
    input: impl Read,
    output: impl Write,
    opt: Options,
    blocks: &[(usize, Options)],
) -> io::Result<()> {
    check_encode(opt, blocks)?;
    encoder::write(input, output, opt, blocks)
}
