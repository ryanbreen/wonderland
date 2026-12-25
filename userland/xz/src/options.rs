//! xz(1), options, custom compressor filter chains, and environment. The words
//! of the errors are the reference's.
use super::*;
use bu_opt::{Arg, OptionValue, Spec};
use bu_xz::{FinderKind, Search};
pub(super) type Usage<T> = Result<T, String>;

const TABLE: &[Spec] = &[
    Spec::new("compress", Some('z'), Arg::Flag),
    Spec::new("decompress", Some('d'), Arg::Flag),
    Spec::new("uncompress", None, Arg::Flag),
    Spec::new("test", Some('t'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("keep", Some('k'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("stdout", Some('c'), Arg::Flag),
    Spec::new("to-stdout", None, Arg::Flag),
    Spec::new("single-stream", None, Arg::Flag),
    Spec::new("no-sync", None, Arg::Flag),
    Spec::new("no-sparse", None, Arg::Flag),
    Spec::new("suffix", Some('S'), Arg::Required),
    Spec::new("files", None, Arg::Optional),
    Spec::new("files0", None, Arg::Optional),
    Spec::new("format", Some('F'), Arg::Required),
    Spec::new("check", Some('C'), Arg::Required),
    Spec::new("ignore-check", None, Arg::Flag),
    Spec::new("block-size", None, Arg::Required),
    Spec::new("block-list", None, Arg::Required),
    Spec::new("flush-timeout", None, Arg::Required),
    Spec::new("memlimit-compress", None, Arg::Required),
    Spec::new("memlimit-decompress", None, Arg::Required),
    Spec::new("memlimit-mt-decompress", None, Arg::Required),
    Spec::new("memlimit", Some('M'), Arg::Required),
    Spec::new("memory", None, Arg::Required),
    Spec::new("no-adjust", None, Arg::Flag),
    Spec::new("threads", Some('T'), Arg::Required),
    Spec::short_only("0", '0'),
    Spec::short_only("1", '1'),
    Spec::short_only("2", '2'),
    Spec::short_only("3", '3'),
    Spec::short_only("4", '4'),
    Spec::short_only("5", '5'),
    Spec::short_only("6", '6'),
    Spec::short_only("7", '7'),
    Spec::short_only("8", '8'),
    Spec::short_only("9", '9'),
    Spec::new("extreme", Some('e'), Arg::Flag),
    Spec::new("fast", None, Arg::Flag),
    Spec::new("best", None, Arg::Flag),
    Spec::new("lzma1", None, Arg::Optional),
    Spec::new("lzma2", None, Arg::Optional),
    Spec::new("x86", None, Arg::Optional),
    Spec::new("powerpc", None, Arg::Optional),
    Spec::new("ia64", None, Arg::Optional),
    Spec::new("arm", None, Arg::Optional),
    Spec::new("armthumb", None, Arg::Optional),
    Spec::new("arm64", None, Arg::Optional),
    Spec::new("sparc", None, Arg::Optional),
    Spec::new("riscv", None, Arg::Optional),
    Spec::new("delta", None, Arg::Optional),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("no-warn", Some('Q'), Arg::Flag),
    Spec::new("robot", None, Arg::Flag),
    Spec::new("info-memory", None, Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("long-help", Some('H'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const CHAIN: &str = "Unsupported filter chain or filter options";
/// The largest dictionary that the reference writes.
const DICT: u64 = 1536 << 20;

/// Read a count with an optional suffix. xz(1), OPTIONS, integer suffixes.
fn number(name: &str, text: &[u8], min: u64, max: u64) -> Usage<u64> {
    if text == b"max" {
        return Ok(max);
    }
    let end = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, suffix) = text.split_at(end);
    let shown = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
    if digits.is_empty() {
        let text = shown(text);
        return Err(format!(
            "{text}: Value is not a non-negative decimal integer"
        ));
    }
    let shift = match suffix.split_first() {
        None => Some(0),
        Some((unit, b"" | b"i" | b"iB" | b"B")) => match unit.to_ascii_lowercase() {
            b'k' => Some(10),
            b'm' => Some(20),
            b'g' => Some(30),
            _ => None,
        },
        _ => None,
    };
    let Some(shift) = shift else {
        return Err(format!(
            "{}: Invalid multiplier suffix\n\
             Valid suffixes are 'KiB' (2^10), 'MiB' (2^20), and 'GiB' (2^30).",
            shown(suffix)
        ));
    };
    digits
        .iter()
        .try_fold(0u64, |n, b| {
            n.checked_mul(10)?.checked_add(u64::from(b - b'0'))
        })
        .and_then(|n| n.checked_mul(1 << shift))
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| format!("Value of the option '{name}' must be in the range [{min}, {max}]"))
}
fn small(name: &str, text: &[u8], min: usize, max: usize) -> Usage<usize> {
    number(name, text, min as u64, max as u64).map(|n| n as usize)
}
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "freebsd"))]
pub(super) fn ram() -> usize {
    bu_sys::configuration::physical_memory().unwrap_or(512 * MIB)
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd")))]
pub(super) fn ram() -> usize {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|line| {
                line.strip_prefix("MemTotal:")?
                    .split_whitespace()
                    .next()?
                    .parse::<usize>()
                    .ok()
            })
        })
        .map_or(512 * MIB, |n| n.saturating_mul(1024))
}
/// xz(1), --threads: without a limit, -T0 keeps to a quarter of the memory.
pub(super) fn soft_limit() -> usize {
    ram() / 4
}
fn memory(name: &str, text: &[u8]) -> Usage<usize> {
    if let Some(share) = text.strip_suffix(b"%") {
        let share = small(&format!("{name}%"), share, 1, 100)?;
        return Ok((ram() as u64 * share as u64 / 100) as usize);
    }
    small(name, text, 0, usize::MAX)
}
/// A limit in a message.
pub(super) fn limit(n: usize) -> String {
    if n < MIB {
        format!("{n} B")
    } else {
        format!("{} MiB", n.div_ceil(MIB))
    }
}

#[derive(Default)]
struct Chain {
    count: usize,
    last: bool,
    /// Whether a filter came after the one that must be last.
    after: bool,
}
impl Chain {
    fn add(&mut self, o: &mut Options, key: &str, args: &[u8]) -> Usage<()> {
        if self.count == 4 {
            return Err("Maximum number of filters is four".into());
        }
        self.after |= self.last;
        let mut settings = vec![];
        let shown = |s: &[u8]| String::from_utf8_lossy(s).into_owned();
        for pair in args.split(|b| *b == b',').filter(|p| !p.is_empty()) {
            let at = pair.iter().position(|b| *b == b'=');
            let Some(at) = at.filter(|&at| at + 1 < pair.len()) else {
                return Err(format!(
                    "{}: Options must be 'name=value' pairs separated with commas",
                    shown(args)
                ));
            };
            settings.push((&pair[..at], &pair[at + 1..]));
        }
        let unknown = |name: &[u8]| Err(format!("{}: Invalid option name", shown(name)));
        if key == "delta" {
            let mut dist = 1;
            for (name, value) in settings {
                match name {
                    b"dist" => dist = small("dist", value, 1, 256)?,
                    _ => return unknown(name),
                }
            }
            if self.count == 3 || self.after {
                self.after = true;
            } else {
                o.delta[self.count] = dist;
            }
        } else {
            self.last = true;
            o.lzma1 = key == "lzma1";
            o.level = 6;
            o.extreme = false;
            let (mut lc, mut lp, mut pb) = (3, 0, 2);
            let mut search = Search::default();
            for (name, value) in settings {
                let wrong = || format!("{}: Invalid option value", shown(value));
                match name {
                    b"preset" => {
                        let (&[level @ b'0'..=b'9'] | &[level @ b'0'..=b'9', b'e']) = value else {
                            let text = shown(value);
                            return Err(format!("Unsupported LZMA1/LZMA2 preset: {text}"));
                        };
                        o.extreme = value.len() == 2;
                        o.level = level - b'0';
                        search = Search::default();
                        (lc, lp, pb) = (3, 0, 2);
                    }
                    b"dict" => search.dict = number("dict", value, 4096, DICT)? as usize,
                    b"lc" => lc = small("lc", value, 0, 4)?,
                    b"lp" => lp = small("lp", value, 0, 4)?,
                    b"pb" => pb = small("pb", value, 0, 4)?,
                    b"mode" => {
                        search.fast = Some(match value {
                            b"fast" => true,
                            b"normal" => false,
                            _ => return Err(wrong()),
                        })
                    }
                    b"mf" => {
                        search.finder = Some(match value {
                            b"bt2" => FinderKind::Bt2,
                            b"bt3" => FinderKind::Bt3,
                            b"bt4" => FinderKind::Bt4,
                            b"hc3" => FinderKind::Hc3,
                            b"hc4" => FinderKind::Hc4,
                            _ => return Err(wrong()),
                        })
                    }
                    b"depth" => search.depth = small("depth", value, 0, u32::MAX as usize)?,
                    b"nice" => search.nice = small("nice", value, 2, 273)?,
                    _ => return unknown(name),
                }
            }
            if lc + lp > 4 {
                return Err("The sum of lc and lp must not exceed 4".into());
            }
            o.search = search;
            // LZMA specification, properties byte.
            o.prop = ((pb * 5 + lp) * 9 + lc) as u8;
        }
        self.count += 1;
        Ok(())
    }
    /// Whether xz can write with these filters.
    fn check(&self, o: &Options) -> Usage<()> {
        if self.count == 0 {
            return Ok(());
        }
        if o.format == Format::Lzma && (self.count != 1 || !o.lzma1) {
            return Err("The .lzma format supports only the LZMA1 filter".into());
        }
        if self.after || !self.last {
            return Err(CHAIN.into());
        }
        if o.lzma1 && !matches!(o.format, Format::Raw | Format::Lzma) {
            return Err("LZMA1 cannot be used with the .xz format".into());
        }
        let (_, nice, finder, _) = o.settings();
        let least = match finder {
            FinderKind::Bt2 => 2,
            FinderKind::Hc3 | FinderKind::Bt3 => 3,
            _ => 4,
        };
        if nice < least {
            return Err(CHAIN.into());
        }
        Ok(())
    }
}
fn splits(value: &[u8]) -> Usage<Vec<usize>> {
    if value.is_empty() {
        return Err(": Invalid argument to --block-list".into());
    }
    let mut list = vec![];
    for item in value.split(|b| *b == b',') {
        if list.last() == Some(&0) {
            return Err("0 can only be used as the last element in --block-list".into());
        }
        let item = match item {
            [b'0', b':', rest @ ..] => rest,
            [chain @ b'1'..=b'9', b':', ..] => {
                let n = chain - b'0';
                return Err(format!(
                    "filter chain {n} used by --block-list but not specified with --filters{n}="
                ));
            }
            _ => item,
        };
        let n = match list.last() {
            Some(&last) if item.is_empty() => last,
            _ => small("block-list", item, 0, usize::MAX)?,
        };
        list.push(n)
    }
    Ok(list)
}
/// The filters as --lzma2 and --delta would give them.
fn filters(o: &Options) -> String {
    let mut text = String::new();
    for dist in o.delta.iter().filter(|&&d| d != 0) {
        text.push_str(&format!("--delta=dist={dist} "));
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
    let mf = match finder {
        FinderKind::Hc3 => "hc3",
        FinderKind::Hc4 => "hc4",
        FinderKind::Bt2 => "bt2",
        FinderKind::Bt3 => "bt3",
        FinderKind::Bt4 => "bt4",
    };
    text + &format!(
        "--lzma{id}=dict={dict},lc={lc},lp={lp},pb={pb},mode={mode},nice={nice},mf={mf},depth={depth}"
    )
}
fn legacy(o: &Options) -> bool {
    o.format == Format::Lzma || o.lzma1
}

impl Command {
    /// Do what one option says. An unread value is a flag's.
    fn option(&mut self, option: &OptionValue, chain: &mut Chain) -> Usage<()> {
        let value = option.value.map(OsStrExt::as_bytes);
        let text = value.unwrap_or_default();
        let shown = || String::from_utf8_lossy(text).into_owned();
        match option.name {
            "compress" => self.mode = Mode::Compress,
            "decompress" | "uncompress" => self.mode = Mode::Decode,
            "test" => self.mode = Mode::Test,
            "list" => self.mode = Mode::List,
            "force" => self.force = true,
            "stdout" | "to-stdout" => self.stdout = true,
            "keep" => self.keep = true,
            "quiet" => self.verbose = (self.verbose - 1).max(-2),
            "verbose" => self.verbose = (self.verbose + 1).min(2),
            "no-warn" => self.no_warn = true,
            "help" => self.info = b'h',
            "long-help" => self.info = b'H',
            "version" => self.info = b'V',
            "info-memory" => self.info = b'M',
            "robot" => self.robot = true,
            "single-stream" => (self.opt.single, self.keep) = (true, true),
            "ignore-check" => self.opt.ignore_check = true,
            "no-sparse" => self.sparse = false,
            "no-sync" => self.sync = false,
            "no-adjust" => self.no_adjust = true,
            "suffix" => {
                if text.is_empty() || text.contains(&b'/') {
                    return Err(format!("{}: Invalid filename suffix", shown()));
                }
                self.suffix = Some(OsString::from_vec(text.to_vec()));
            }
            key @ ("files" | "files0") => {
                if self.names.is_some() {
                    let text = "Only one file can be specified with '--files' or '--files0'.";
                    return Err(text.into());
                }
                let open = |name: &OsStr| File::open(name).map(|file| (name.to_owned(), file));
                let list = option.value.map(open).transpose();
                let list = list.map_err(|e| format!("{}: {}", shown(), bu_diag::file_error(&e)))?;
                self.names = Some((list, if key == "files" { b'\n' } else { 0 }));
            }
            "format" => {
                self.opt.format = match text {
                    b"auto" => Format::Auto,
                    b"xz" => Format::Xz,
                    b"lzma" | b"alone" => Format::Lzma,
                    b"raw" => Format::Raw,
                    b"lzip" => Format::Lzip,
                    _ => return Err(format!("{}: Unknown file format type", shown())),
                }
            }
            "check" => {
                self.opt.check = match text {
                    b"none" => 0,
                    b"crc32" => 1,
                    b"crc64" => 4,
                    b"sha256" => 10,
                    _ => return Err(format!("{}: Unsupported integrity check type", shown())),
                }
            }
            "memlimit" | "memory" => {
                let n = memory("memlimit", text)?;
                self.decode = n;
                self.compress = n;
                self.opt.mt_memory = n;
            }
            key @ "memlimit-compress" => self.compress = memory(key, text)?,
            key @ "memlimit-decompress" => self.decode = memory(key, text)?,
            key @ "memlimit-mt-decompress" => self.opt.mt_memory = memory(key, text)?,
            key @ "threads" => {
                self.opt.threads = small(key, text.strip_prefix(b"+").unwrap_or(text), 0, 16384)?;
                self.opt.threaded_one = text == b"+1";
            }
            key @ "block-size" => self.opt.block_size = small(key, text, 0, isize::MAX as usize)?,
            "block-list" => self.blocks = splits(text)?,
            key @ "flush-timeout" => {
                self.timeout = number(key, text, 0, u64::MAX)?.min(i32::MAX as u64) as usize
            }
            key @ ("lzma1" | "lzma2" | "delta") => chain.add(&mut self.opt, key, text)?,
            "x86" | "powerpc" | "ia64" | "arm" | "armthumb" | "sparc" | "arm64" | "riscv" => {
                return Err(bu_xz::BCJ.into())
            }
            preset => {
                if chain.count != 0 {
                    self.opt.search = Search::default();
                    self.opt.delta = [0; 3];
                    self.opt.prop = Options::default().prop;
                    self.opt.lzma1 = false;
                    *chain = Chain::default();
                }
                match preset {
                    "extreme" => self.opt.extreme = true,
                    "fast" => self.opt.level = 0,
                    "best" => self.opt.level = 9,
                    digit => self.opt.level = digit.as_bytes()[0] - b'0',
                }
            }
        }
        Ok(())
    }
    /// Take options in order, as far as one that asks for a report.
    fn read(&mut self, name: &str, args: &[OsString], chain: &mut Chain) -> Usage<Vec<OsString>> {
        let (parsed, result) = bu_opt::getopt_partial(TABLE, args);
        for option in &parsed.options {
            self.option(option, chain).map_err(|e| self.loud(e))?;
            if self.info != 0 {
                return Ok(vec![]);
            }
        }
        result.map_err(|e| {
            let hint = self.loud(format!("\nTry '{name} --help' for more information."));
            format!("{}{hint}", e.to_string_lossy())
        })?;
        Ok(parsed.operands.into_iter().map(OsStr::to_owned).collect())
    }
    /// An error, or nothing when -qq silences it.
    fn loud(&self, error: impl Into<String>) -> String {
        if self.verbose > -2 {
            error.into()
        } else {
            String::new()
        }
    }
    pub(super) fn parse(name: &str, argv: impl Iterator<Item = OsString>) -> Usage<Self> {
        let old = matches!(name, "lzma" | "unlzma" | "lzcat");
        let mut c = Self {
            mode: if matches!(name, "xz" | "lzma") {
                Mode::Compress
            } else {
                Mode::Decode
            },
            opt: Options {
                format: if old { Format::Lzma } else { Format::Auto },
                ..Options::default()
            },
            stdout: name.ends_with("cat"),
            sparse: true,
            sync: true,
            ..Self::default()
        };
        let mut chain = Chain::default();
        for var in ["XZ_DEFAULTS", "XZ_OPT"] {
            if let Some(v) = env::var_os(var) {
                let words: Vec<_> = v
                    .as_bytes()
                    .split(|b| b.is_ascii_whitespace())
                    .filter(|s| !s.is_empty())
                    .map(|v| OsString::from_vec(v.to_vec()))
                    .collect();
                c.read(name, &words, &mut chain)?;
            }
        }
        let args: Vec<_> = argv.skip(1).collect();
        c.files = c.read(name, &args, &mut chain)?;
        if c.info != 0 {
            return Ok(c);
        }
        c.finish(name, &chain).map_err(|e| c.loud(e))?;
        Ok(c)
    }
    /// Check the options together, and fit compression into its memory limit.
    fn finish(&mut self, name: &str, chain: &Chain) -> Usage<()> {
        if self.robot && self.mode != Mode::List {
            let text = "Compression and decompression with --robot are not supported yet.";
            return Err(text.into());
        }
        if self.files.is_empty() && self.names.is_none() {
            self.files.push("-".into())
        }
        let (stdout, force, mode) = (self.stdout, self.force, self.mode);
        let o = &mut self.opt;
        o.passthrough = stdout && force && mode == Mode::Decode;
        let named = self.names.is_some() || self.files.iter().any(|p| p != "-");
        if o.format == Format::Raw
            && self.suffix.is_none()
            && named
            && !stdout
            && matches!(mode, Mode::Compress | Mode::Decode)
        {
            let text = "With --format=raw, --suffix=.SUF is required unless writing to stdout";
            return Err(text.into());
        }
        if o.format == Format::Raw && chain.count == 0 && self.verbose >= 0 {
            bu_sys::eprintln!("{name}: Using a preset in raw mode is discouraged.\n{name}: The exact options of the presets may vary between software versions.")
        }
        if mode == Mode::Compress || o.format == Format::Raw {
            chain.check(o)?;
        }
        if mode != Mode::Compress {
            o.memory = self.decode;
            if o.mt_memory == 0 {
                o.mt_memory = soft_limit();
            }
            if o.format == Format::Raw && mode != Mode::List && self.verbose > 1 {
                bu_sys::eprintln!("{name}: Filter chain: {}", filters(&self.opt));
                self.needs(name, self.opt.dict() + MIB / 2, self.decode);
            }
            return Ok(());
        }
        if o.format == Format::Lzip {
            return Err("Compression of lzip files (.lz) is not supported".into());
        }
        if self.timeout > 0 || matches!(o.format, Format::Lzma | Format::Raw) {
            (o.threads, o.threaded_one) = (1, false)
        }
        if self.timeout > 0 && (o.lzma1 || o.format == Format::Lzma) {
            return Err("Filter chain 0 is incompatible with --flush-timeout".into());
        }
        self.fit(name)
    }
    /// With -vv, say how much memory something needs.
    fn needs(&self, name: &str, need: usize, most: usize) {
        let bound = match most {
            0 | usize::MAX => "The limiter is disabled".into(),
            n => format!("The limit is {}", limit(n)),
        };
        let need = need.div_ceil(MIB);
        bu_sys::eprintln!("{name}: {need} MiB of memory is required. {bound}.");
    }
    /// xz(1), --memlimit-compress: use fewer threads first, then one thread
    /// without the threaded format, then a smaller dictionary.
    fn fit(&mut self, name: &str) -> Usage<()> {
        let most = match self.compress {
            0 => usize::MAX,
            n => n,
        };
        let details = self.verbose > 1;
        let o = &mut self.opt;
        // Without a limit, only a thread count that xz chose is kept low.
        o.memory = if self.compress == 0 && o.threads == 0 {
            soft_limit()
        } else {
            most
        };
        let threaded = o.threaded();
        let longest = self.blocks.iter().max();
        if let (Some(&n), Some(1..)) = (longest, self.blocks.last()) {
            if o.block_size == 0 && threaded {
                o.block_size = n;
            }
        }
        let (each, threads) = (o.worker_memory(), o.requested());
        let fitting = (o.memory / each).min(threads);
        let need = each.saturating_mul(if threaded { threads } else { 1 });
        let (one, budget) = (o.encoder_memory(), o.memory);
        if details {
            bu_sys::eprintln!("{name}: Filter chain: {}", filters(&self.opt));
            if threaded {
                bu_sys::eprintln!("{name}: Using up to {threads} threads.");
            }
            self.needs(name, need, most);
            // The window, and the decoder's own tables.
            let decoder = (self.opt.dict() + MIB / 2).div_ceil(MIB);
            bu_sys::eprintln!("{name}: Decompression will need {decoder} MiB of memory.");
        }
        if threaded && fitting > 0 {
            if details && fitting < threads {
                bu_sys::eprintln!("{name}: Reduced the number of threads from {threads} to {fitting} to not exceed the memory usage limit of {} MiB", budget.div_ceil(MIB));
            }
            return Ok(());
        }
        if threaded && self.compress == 0 {
            // One thread of the threaded format is always allowed.
            return Ok(());
        }
        let shown = most.div_ceil(MIB);
        if threaded && !self.no_adjust {
            if self.verbose >= 0 {
                bu_sys::eprintln!("{name}: Switching to single-threaded mode to not exceed the memory usage limit of {shown} MiB");
            }
            (self.opt.threads, self.opt.threaded_one) = (1, false);
        } else if threaded {
            return Err(self.too_low(each));
        }
        if one <= most {
            return Ok(());
        }
        if self.no_adjust || self.opt.format == Format::Raw {
            return Err(self.too_low(one));
        }
        let old = self.opt.dict();
        for dict in (1..=old / MIB).rev() {
            self.opt.search.dict = dict * MIB;
            if self.opt.encoder_memory() <= most {
                if self.verbose >= 0 {
                    let id = if legacy(&self.opt) { 1 } else { 2 };
                    bu_sys::eprintln!("{name}: Adjusted LZMA{id} dictionary size from {} MiB to {dict} MiB to not exceed the memory usage limit of {shown} MiB", old.div_ceil(MIB));
                }
                return Ok(());
            }
        }
        Err(self.too_low(self.opt.encoder_memory()))
    }
    fn too_low(&self, need: usize) -> String {
        format!(
            "Memory usage limit is too low for the given filter setup.\n\
             {} MiB of memory is required. The limit is {}.",
            need.div_ceil(MIB),
            limit(self.compress)
        )
    }
}
