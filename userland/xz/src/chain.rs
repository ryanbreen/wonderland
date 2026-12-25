//! xz(1), custom compressor filter chains, in both spellings: an option for
//! each filter, and --filters with the whole chain. The words of the errors are
//! the reference's.
use super::options::{number, scale, small, Usage};
use bu_xz::{Branch, Filter, FinderKind, Format, Options, Search, MIB};

const CHAIN: &str = "Unsupported filter chain or filter options";
/// The largest dictionary that the reference writes.
const DICT: u64 = 1536 * MIB as u64;
/// The filters that --filters-help lists, in its order. LZMA1 is not for XZ.
const NAMES: [&str; 10] = [
    "lzma2", "x86", "arm", "armthumb", "arm64", "riscv", "powerpc", "ia64", "sparc", "delta",
];
const LZMA: [&str; 9] = [
    "preset", "dict", "lc", "lp", "pb", "mode", "nice", "mf", "depth",
];
const FINDERS: [&str; 5] = ["hc3", "hc4", "bt2", "bt3", "bt4"];

/// What a setting of a filter takes.
enum Kind {
    /// A digit, and e for the extreme one.
    Preset,
    Word(&'static [&'static str]),
    /// The least and the most.
    Number(u64, u64),
    /// The same, with an optional suffix such as KiB.
    Size(u64, u64),
}
fn settings(filter: &str) -> &'static [&'static str] {
    match filter {
        "lzma1" | "lzma2" => &LZMA,
        "delta" => &["dist"],
        _ => &["start"],
    }
}
fn kind(filter: &str, name: &str) -> Option<Kind> {
    if !settings(filter).contains(&name) {
        return None;
    }
    Some(match name {
        "preset" => Kind::Preset,
        "dict" => Kind::Size(4096, DICT),
        "start" => Kind::Size(0, u32::MAX.into()),
        "dist" => Kind::Number(1, 256),
        "nice" => Kind::Number(2, 273),
        "depth" => Kind::Number(0, u32::MAX.into()),
        "mode" => Kind::Word(&["fast", "normal"]),
        "mf" => Kind::Word(&FINDERS),
        _ => Kind::Number(0, 4), // lc, lp, and pb
    })
}
/// The preset, with 16 for the extreme one. An error says how far it is good.
fn preset(text: &[u8]) -> Result<u64, usize> {
    let Some(level @ b'0'..=b'9') = text.first() else {
        return Err(0);
    };
    match text[1..].iter().position(|&b| b != b'e') {
        Some(n) => Err(n + 1),
        None => Ok(u64::from(level - b'0') + 16 * u64::from(text.len() > 1)),
    }
}

/// One filter, while its settings are read.
struct Part {
    filter: Option<Filter>,
    legacy: bool,
    preset: u64,
    search: Search,
    /// lc, lp, and pb
    bits: [u8; 3],
}
impl Part {
    /// None if there is no such filter.
    fn new(name: &str) -> Option<Self> {
        let filter = match name {
            "lzma1" | "lzma2" => None,
            "delta" => Some(Filter::Delta(1)),
            _ => Some(Filter::Branch(Branch::new(name)?, 0)),
        };
        Some(Self {
            filter,
            legacy: name == "lzma1",
            preset: 6,
            search: Search::default(),
            bits: [3, 0, 2],
        })
    }
    /// Take a setting. The value is within the bounds of its kind, and a word
    /// is its place in the list.
    fn set(&mut self, name: &str, n: u64) {
        let count = n as usize;
        match name {
            "preset" => {
                self.preset = n;
                self.search = Search::default();
                self.bits = [3, 0, 2];
            }
            "dict" => self.search.dict = count,
            "lc" => self.bits[0] = n as u8,
            "lp" => self.bits[1] = n as u8,
            "pb" => self.bits[2] = n as u8,
            "mode" => self.search.fast = Some(n == 0),
            "nice" => self.search.nice = count,
            "mf" => {
                use FinderKind::*;
                self.search.finder = Some([Hc3, Hc4, Bt2, Bt3, Bt4][count])
            }
            "depth" => self.search.depth = count,
            "dist" => self.filter = Some(Filter::Delta(count)),
            _ => {
                if let Some(Filter::Branch(_, start)) = &mut self.filter {
                    *start = n as u32
                }
            }
        }
    }
    fn fits(&self) -> bool {
        self.bits[0] + self.bits[1] <= 4
    }
}

#[derive(Default)]
pub(super) struct Chain {
    pub(super) count: usize,
    last: bool,
    /// Whether a filter came after the one that must be last.
    after: bool,
    /// Whether --filters gave it. The next filter starts another chain.
    whole: bool,
}
impl Chain {
    /// Take the filters of a chain away.
    pub(super) fn clear(&mut self, o: &mut Options) {
        let plain = Options::default();
        (o.search, o.filters) = (plain.search, plain.filters);
        (o.prop, o.lzma1) = (plain.prop, false);
        *self = Self::default();
    }
    fn put(&mut self, o: &mut Options, part: Part) {
        self.after |= self.last;
        match part.filter {
            Some(_) => {
                if let Some(place) = o.filters.get_mut(self.count) {
                    *place = part.filter;
                }
            }
            None => {
                self.last = true;
                o.lzma1 = part.legacy;
                o.level = (part.preset % 16) as u8;
                o.extreme = part.preset >= 16;
                o.search = part.search;
                // LZMA specification, properties byte.
                let [lc, lp, pb] = part.bits;
                o.prop = (pb * 5 + lp) * 9 + lc;
            }
        }
        self.count += 1;
    }
    /// An option such as --lzma2=dict=1MiB.
    pub(super) fn add(&mut self, o: &mut Options, key: &str, args: &[u8]) -> Usage<()> {
        if self.whole {
            self.clear(o);
        }
        if self.count == 4 {
            return Err("Maximum number of filters is four".into());
        }
        let shown = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
        let mut pairs = vec![];
        for pair in args.split(|b| *b == b',').filter(|p| !p.is_empty()) {
            let at = pair.iter().position(|b| *b == b'=');
            let Some(at) = at.filter(|&at| at + 1 < pair.len()) else {
                return Err(format!(
                    "{}: Options must be 'name=value' pairs separated with commas",
                    shown(args)
                ));
            };
            pairs.push((shown(&pair[..at]), &pair[at + 1..]));
        }
        let mut part = Part::new(key).ok_or(CHAIN)?;
        for (name, value) in pairs {
            let n = match kind(key, &name) {
                None => return Err(format!("{name}: Invalid option name")),
                Some(Kind::Number(min, max) | Kind::Size(min, max)) => {
                    number(&name, value, min, max)?
                }
                Some(Kind::Word(list)) => list
                    .iter()
                    .position(|word| word.as_bytes() == value)
                    .ok_or_else(|| format!("{}: Invalid option value", shown(value)))?
                    as u64,
                Some(Kind::Preset) => preset(value)
                    .ok()
                    .filter(|_| value.len() < 3)
                    .ok_or_else(|| format!("Unsupported LZMA1/LZMA2 preset: {}", shown(value)))?,
            };
            part.set(&name, n);
        }
        if !part.fits() {
            return Err("The sum of lc and lp must not exceed 4".into());
        }
        self.put(o, part);
        Ok(())
    }
    /// The text of --filters, or of --filtersN for a chain of --block-list.
    pub(super) fn read(&mut self, o: &mut Options, option: &str, text: &[u8]) -> Usage<()> {
        self.clear(o);
        self.whole = true;
        self.parse(o, text, option == "filters")
            .map_err(|(at, reason)| {
                let space = " ".repeat(String::from_utf8_lossy(&text[..at]).chars().count());
                let text = String::from_utf8_lossy(text);
                format!("Error in --{option}=FILTERS option:\n{text}\n{space}^\n{reason}")
            })
    }
    /// An error comes with its place in the text.
    fn parse(
        &mut self,
        o: &mut Options,
        text: &[u8],
        legacy: bool,
    ) -> Result<(), (usize, &'static str)> {
        let spaces = |at: usize| at + text[at..].iter().take_while(|&&b| b == b' ').count();
        let mut at = spaces(0);
        match &text[at..] {
            [] => {
                let reason = "Empty string is not allowed, try '6' if a default value is needed";
                return Err((at, reason));
            }
            [b'0'..=b'9', ..] | [b'-', b'0'..=b'9', ..] => {
                at += usize::from(text[at] == b'-');
                let end = text[at..].iter().position(|&b| b == b' ');
                let end = end.map_or(text.len(), |n| at + n);
                let n = match preset(&text[at..end]) {
                    Ok(n) if spaces(end) == text.len() => n,
                    Err(n @ 1..) => return Err((at + n, "Unsupported flag in the preset")),
                    _ => return Err((at, "Unsupported preset")),
                };
                let mut part = Part::new("lzma2").ok_or((at, CHAIN))?;
                part.set("preset", n);
                self.put(o, part);
                return Ok(());
            }
            _ => {}
        }
        while at < text.len() {
            if self.count == 4 {
                return Err((at, "The maximum number of filters is four"));
            }
            if text[at..].starts_with(b"--") {
                at += 2;
            }
            // A filter ends before a space or two dashes.
            let rest = &text[at..];
            let end = (0..rest.len())
                .find(|&n| rest[n] == b' ' || rest[n..].starts_with(b"--"))
                .unwrap_or(rest.len());
            if end == 0 {
                return Err((at, "Filter name is missing"));
            }
            self.one(o, at, &rest[..end], legacy)?;
            at = spaces(at + end);
        }
        if self.after || !self.last {
            let reason = "Invalid filter chain ('lzma2' missing at the end?)";
            return Err((at, reason));
        }
        Ok(())
    }
    /// One filter with its settings, which starts at `at`.
    fn one(
        &mut self,
        o: &mut Options,
        at: usize,
        text: &[u8],
        legacy: bool,
    ) -> Result<(), (usize, &'static str)> {
        let end = text.iter().position(|b| matches!(b, b':' | b'='));
        let end = end.unwrap_or(text.len());
        let filter = std::str::from_utf8(&text[..end]).unwrap_or_default();
        let mut part = Part::new(filter).ok_or((at, "Unknown filter name"))?;
        if part.legacy && !legacy {
            return Err((at, "This filter cannot be used in the .xz format"));
        }
        let mut next = end + 1;
        while next < text.len() {
            let from = next;
            let pair = text[from..].split(|&b| b == b',').next().unwrap_or(b"");
            next += pair.len() + 1;
            if pair.is_empty() {
                continue;
            }
            let Some(n @ 1..) = pair.iter().position(|&b| b == b'=') else {
                let reason = "Options must be 'name=value' pairs separated with commas";
                return Err((at + from, reason));
            };
            let name = std::str::from_utf8(&pair[..n]).unwrap_or_default();
            let kind = kind(filter, name).ok_or((at + from, "Unknown option name"))?;
            let (from, value) = (at + from + n + 1, &pair[n + 1..]);
            if value.is_empty() {
                return Err((from, "Option value cannot be empty"));
            }
            let n = match kind {
                Kind::Word(list) => {
                    list.iter()
                        .position(|word| word.as_bytes() == value)
                        .ok_or((from, "Invalid option value"))? as u64
                }
                Kind::Preset => preset(value).map_err(|n| match n {
                    0 => (from, "Unsupported preset"),
                    n => (from + n, "Unsupported flag in the preset"),
                })?,
                Kind::Number(min, max) => {
                    count(value, min, max, false).map_err(|(n, reason)| (from + n, reason))?
                }
                Kind::Size(min, max) => {
                    count(value, min, max, true).map_err(|(n, reason)| (from + n, reason))?
                }
            };
            part.set(name, n);
        }
        if !part.fits() {
            let reason = "The sum of lc and lp must not exceed 4";
            return Err((at + text.len(), reason));
        }
        self.put(o, part);
        Ok(())
    }
    /// Whether xz can work with these filters.
    pub(super) fn check(&self, o: &Options, compress: bool) -> Usage<()> {
        if self.count == 0 {
            return Ok(());
        }
        if o.format == Format::Lzma && (self.count != 1 || !o.lzma1) {
            return Err("The .lzma format supports only the LZMA1 filter".into());
        }
        if !self.last && compress {
            return Err("Unsupported options in filter chain 0".into());
        }
        if self.after || !self.last {
            return Err(CHAIN.into());
        }
        if o.lzma1 && !matches!(o.format, Format::Raw | Format::Lzma) {
            return Err("LZMA1 cannot be used with the .xz format".into());
        }
        Ok(())
    }
}
/// The number that a setting in --filters has.
fn count(text: &[u8], min: u64, max: u64, sizes: bool) -> Result<u64, (usize, &'static str)> {
    let end = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, suffix) = text.split_at(end);
    if end == 0 {
        return Err((0, "Value is not a non-negative decimal integer"));
    }
    if !suffix.is_empty() && !sizes {
        let reason = "This option does not support any multiplier suffixes";
        return Err((end, reason));
    }
    let shift = scale(suffix).ok_or((end, "Invalid multiplier suffix (KiB, MiB, or GiB)"))?;
    small("", digits, 0, usize::MAX >> shift)
        .ok()
        .map(|n| (n as u64) << shift)
        .filter(|n| (min..=max).contains(n))
        .ok_or((0, "Value out of range"))
}
/// Whether an encoder with these filters can send out what it has when the
/// input pauses. A branch filter may have to wait for more.
pub(super) fn flushes(o: &Options) -> bool {
    let branch = |f: &Option<Filter>| matches!(f, Some(Filter::Branch(..)));
    !(o.lzma1 || o.format == Format::Lzma || o.filters.iter().any(branch))
}

/// The filters as --lzma2 and the others would give them.
pub(super) fn describe(o: &Options) -> String {
    let mut text = String::new();
    for filter in o.filters.iter().flatten() {
        text += &format!("{filter} ");
    }
    let dict = match o.dict() {
        n if n % MIB == 0 => format!("{}MiB", n / MIB),
        n if n % 1024 == 0 => format!("{}KiB", n / 1024),
        n => n.to_string(),
    };
    let (fast, nice, finder, depth) = o.settings();
    let (lc, lp, pb) = (o.prop % 9, o.prop / 9 % 5, o.prop / 45);
    let id = if legacy(o) { 1 } else { 2 };
    let mode = if fast { "fast" } else { "normal" };
    let mf = FINDERS[finder as usize];
    text + &format!(
        "--lzma{id}=dict={dict},lc={lc},lp={lp},pb={pb},mode={mode},nice={nice},mf={mf},depth={depth}"
    )
}
pub(super) fn legacy(o: &Options) -> bool {
    o.format == Format::Lzma || o.lzma1
}

/// What --filters-help prints.
pub(super) fn help() -> String {
    let mut text = String::from(
        "A chain is one preset, 0 to 9 with an optional e, or up to four filters
separated by spaces or --. Settings follow a filter after a colon, with
commas between them. The last filter is lzma2. --filters=CHAIN is for all of
the data, and --filters1=CHAIN to --filters9=CHAIN are for --block-list.

The filters and what their settings take:
",
    );
    for name in NAMES {
        let takes = settings(name).iter().filter_map(|setting| {
            let value = match kind(name, setting)? {
                Kind::Preset => "0-9[e]".into(),
                Kind::Word(list) => list.join("|"),
                Kind::Number(min, max) => format!("{min}-{max}"),
                Kind::Size(4096, _) => format!("4KiB-{}MiB", DICT >> 20),
                Kind::Size(min, max) => format!("{min}-{max}"),
            };
            Some(format!("{setting}=<{value}>"))
        });
        text += &format!("{name}:{}\n", takes.collect::<Vec<_>>().join(","));
    }
    text
}
