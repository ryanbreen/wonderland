#![forbid(unsafe_code)]
const HELP: &str = "Usage: od [OPTION]... [FILE]...
A final +OFFSET skips octal bytes. Append . for decimal or b for blocks.
Show input in blocks. -A d|o|x|n selects offsets. -t acdfoux accepts numeric sizes and z adds text.
-j N skips bytes, -N N limits bytes, -w[N] sets row size, -v keeps duplicates.
-c shows escapes, -x hex words, -S N or --strings[=N] terminated strings. --endian=big|little sets byte order.
";

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    cell::Cell,
    ffi::OsStr,
    fs::File,
    io::{self, BufReader, IsTerminal, Read, Seek, SeekFrom, Write},
    os::fd::AsFd,
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("traditional", None, Arg::Flag),
    Spec::new("address-radix", Some('A'), Arg::Required),
    Spec::new("format", Some('t'), Arg::Required),
    Spec::new("skip-bytes", Some('j'), Arg::Required),
    Spec::new("read-bytes", Some('N'), Arg::Required),
    Spec::new("width", Some('w'), Arg::Optional),
    Spec::new("output-duplicates", Some('v'), Arg::Flag),
    Spec::new("endian", None, Arg::Required),
    Spec::new("strings", None, Arg::Optional),
    Spec::new("S", Some('S'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    Spec::new("a", Some('a'), Arg::Flag),
    Spec::new("o1", Some('b'), Arg::Flag),
    Spec::new("c", Some('c'), Arg::Flag),
    Spec::new("u2", Some('d'), Arg::Flag),
    Spec::new("u4", Some('D'), Arg::Flag),
    Spec::new("f4", Some('f'), Arg::Flag),
    Spec::new("f8", Some('F'), Arg::Flag),
    Spec::new("f8", Some('e'), Arg::Flag),
    Spec::new("x2", Some('h'), Arg::Flag),
    Spec::new("x2", Some('x'), Arg::Flag),
    Spec::new("x4", Some('H'), Arg::Flag),
    Spec::new("x4", Some('X'), Arg::Flag),
    Spec::new("d2", Some('s'), Arg::Flag),
    Spec::new("d4", Some('i'), Arg::Flag),
    Spec::new("d8", Some('l'), Arg::Flag),
    Spec::new("d8", Some('I'), Arg::Flag),
    Spec::new("d8", Some('L'), Arg::Flag),
    Spec::new("o2", Some('B'), Arg::Flag),
    Spec::new("o2", Some('o'), Arg::Flag),
    Spec::new("o4", Some('O'), Arg::Flag),
];

fn number(s: &str) -> io::Result<u64> {
    let (s, scale) = if let Some(n) = s.strip_suffix("KiB") {
        (n, 1024)
    } else if let Some(n) = s.strip_suffix("kB") {
        (n, 1000)
    } else {
        match s.as_bytes().last() {
            Some(b'b') if !s.starts_with("0x") => (&s[..s.len() - 1], 512),
            Some(b'k' | b'K') => (&s[..s.len() - 1], 1024),
            Some(b'm' | b'M') => (&s[..s.len() - 1], 1048576),
            Some(b'G') => (&s[..s.len() - 1], 1073741824),
            _ => (s, 1),
        }
    };
    let n = if let Some(hex) = s.strip_prefix("0x") {
        u64::from_str_radix(hex, 16)
    } else if s.starts_with('0') {
        u64::from_str_radix(s, 8)
    } else {
        s.parse()
    };
    n.ok()
        .and_then(|v| v.checked_mul(scale))
        .ok_or_else(|| io::Error::other(format!("invalid number: '{s}'")))
}

const NAMES: &str = "nul soh stx etx eot enq ack bel bs ht nl vt ff cr so si \
    dle dc1 dc2 dc3 dc4 nak syn etb can em sub esc fs gs rs us sp";

struct Field {
    kind: char,
    size: usize,
    z: bool,
}

fn fields(mut s: &str, formats: &mut Vec<Field>) -> io::Result<()> {
    if s.is_empty() {
        return Err(io::Error::other("empty type string"));
    }
    while let Some(kind) = s.chars().next() {
        if !"acdfoux".contains(kind) {
            return Err(io::Error::other(format!("invalid type string '{s}'")));
        }
        s = &s[1..];
        let mut size = 1;
        if !matches!(kind, 'a' | 'c') {
            let suffix = s.trim_start_matches(|c: char| c.is_ascii_digit());
            size = if suffix.len() != s.len() {
                let n = s[..s.len() - suffix.len()].parse().unwrap_or(0);
                s = suffix;
                n
            } else {
                match (kind, s.as_bytes().first()) {
                    ('f', Some(b'F')) => {
                        s = &s[1..];
                        4
                    }
                    ('f', Some(b'D')) => {
                        s = &s[1..];
                        8
                    }
                    ('f', _) => 8,
                    (_, Some(b'C')) => {
                        s = &s[1..];
                        1
                    }
                    (_, Some(b'S')) => {
                        s = &s[1..];
                        2
                    }
                    (_, Some(b'I')) => {
                        s = &s[1..];
                        4
                    }
                    (_, Some(b'L')) => {
                        s = &s[1..];
                        8
                    }
                    _ => 4,
                }
            };
            if !matches!(size, 1 | 2 | 4 | 8) || (kind == 'f' && size < 4) {
                return Err(io::Error::other(format!("invalid type size {size}")));
            }
        }
        let z = s.starts_with('z');
        if z {
            s = &s[1..]
        }
        formats.push(Field { kind, size, z });
    }
    Ok(())
}

fn printable(b: u8) -> bool {
    (b' '..=b'~').contains(&b)
}

// Use the shortest round-trippable digits with %g's fixed-point range.
// Start at FLT_DIG or DBL_DIG and widen for values needing more digits.
fn float(
    value: impl std::fmt::Display + std::fmt::LowerExp + Copy + Into<f64>,
    precision: i32,
) -> Vec<u8> {
    let exact: f64 = value.into();
    if exact.is_nan() && exact.is_sign_negative() {
        return b"-nan".to_vec();
    }
    let scientific = format!("{value:e}");
    let Some((digits, exponent)) = scientific.split_once('e') else {
        return scientific.to_ascii_lowercase().into_bytes();
    };
    let exponent: i32 = exponent.parse().unwrap();
    let significant = digits.bytes().filter(u8::is_ascii_digit).count() as i32;
    if (-4..precision.max(significant)).contains(&exponent) {
        let places = (significant - 1 - exponent).max(0) as usize;
        format!("{value:.places$}").into_bytes()
    } else {
        let places = (significant - 1) as usize;
        let rounded = format!("{value:.places$e}");
        let mantissa = rounded.split_once('e').unwrap().0;
        format!("{mantissa}e{exponent:+03}").into_bytes()
    }
}

/// Add `width` digits of `bits` bits each.
fn digits(n: u64, bits: usize, width: usize, out: &mut Vec<u8>) {
    let mask = (1 << bits) - 1;
    out.extend(
        (0..width)
            .rev()
            .map(|i| b"0123456789abcdef"[(n >> (i * bits) & mask) as usize]),
    )
}

impl Field {
    fn width(&self) -> usize {
        let bits = self.size * 8;
        match self.kind {
            'a' | 'c' => 3,
            'x' => bits / 4,
            'o' => bits.div_ceil(3),
            'u' => [3, 5, 10, 20][self.size.ilog2() as usize],
            'd' => [4, 6, 11, 20][self.size.ilog2() as usize],
            'f' if bits == 32 => 15,
            _ => 24,
        }
    }
    /// Add one value to `out`, without its padding.
    fn render(&self, bytes: &[u8], big: bool, out: &mut Vec<u8>) {
        let mut a = [0; 8];
        a[..bytes.len()].copy_from_slice(bytes);
        if big {
            a[..self.size].reverse()
        }
        let n = u64::from_le_bytes(a);
        let b = a[0];
        let w = self.width();
        match self.kind {
            'a' => match b & 127 {
                0..=32 => out.extend_from_slice(
                    NAMES
                        .split_whitespace()
                        .nth((b & 127) as usize)
                        .unwrap()
                        .as_bytes(),
                ),
                127 => out.extend_from_slice(b"del"),
                c => out.push(c),
            },
            'c' => match b {
                0 => out.extend_from_slice(b"\\0"),
                7..=13 => out.extend_from_slice(&[b'\\', b"abtnvfr"[usize::from(b - 7)]]),
                _ if printable(b) => out.push(b),
                _ => digits(n, 3, 3, out),
            },
            'x' => digits(n, 4, w, out),
            'o' => digits(n, 3, w, out),
            'd' => {
                let shift = 64 - 8 * self.size;
                let n = ((n << shift) as i64) >> shift;
                out.extend_from_slice(n.to_string().as_bytes())
            }
            'f' if self.size == 4 => out.extend(float(f32::from_bits(n as u32), 6)),
            'f' => out.extend(float(f64::from_bits(n), 15)),
            _ => out.extend_from_slice(n.to_string().as_bytes()),
        }
    }
}

fn address(radix: &str, n: u64) -> String {
    match radix {
        "x" => format!("{n:06x}"),
        "d" => format!("{n:07}"),
        "o" => format!("{n:07o}"),
        _ => String::new(),
    }
}

fn offset(word: &std::ffi::OsStr) -> Option<u64> {
    let text = word.to_str()?;
    let body = text.strip_prefix('+').unwrap_or(text);
    if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        return u64::from_str_radix(hex, 16).ok();
    }
    let digits = body.strip_suffix('b').unwrap_or(body);
    let value = if let Some(decimal) = digits.strip_suffix('.') {
        decimal.parse::<u64>().ok()?
    } else {
        u64::from_str_radix(digits, 8).ok()?
    };
    value.checked_mul(if digits == body { 1 } else { 512 })
}

/// The operands, read one after the other. Each one opens when it is reached,
/// so a limit that ends before it leaves it alone. Standard input has no shared
/// buffer: the bytes past the limit are for whoever reads it next.
struct Files<'a> {
    names: std::vec::IntoIter<&'a OsStr>,
    name: &'a OsStr,
    /// The current operand, with the error of a standard input that is closed.
    file: Option<io::Result<File>>,
    /// Whether any operand opened.
    opened: bool,
    /// Whether a closed standard input was reached.
    closed: bool,
    status: &'a Cell<u8>,
}
impl<'a> Files<'a> {
    fn new(mut names: Vec<&'a OsStr>, status: &'a Cell<u8>) -> Self {
        if names.is_empty() {
            names.push(OsStr::new("-"))
        }
        let mut files = Self {
            names: names.into_iter(),
            name: OsStr::new("-"),
            file: None,
            opened: false,
            closed: false,
            status,
        };
        files.advance();
        files
    }
    /// Open the next operand that can be opened.
    fn advance(&mut self) {
        self.file = None;
        while let Some(name) = self.names.next() {
            self.name = name;
            let file = if name == "-" {
                bu_sys::stdin()
                    .and_then(|f| f.as_fd().try_clone_to_owned())
                    .map(File::from)
            } else {
                match File::open(name) {
                    Err(e) => {
                        self.report(&e);
                        continue;
                    }
                    file => file,
                }
            };
            self.opened = true;
            self.closed |= file.is_err();
            self.file = Some(file);
            return;
        }
    }
    fn report(&self, e: &io::Error) {
        let name = if self.name == "-" {
            "'standard input'".to_owned()
        } else {
            bu_diag::input_name(self.name)
        };
        Diagnostics("od").error(format_args!("{name}: {}", bu_diag::file_error(e)), 1);
        self.status.set(1);
    }
    /// Pass over bytes at the front, and return how many were not there.
    fn skip(&mut self, mut count: u64) -> u64 {
        while count > 0 {
            let Some(file) = self.file.take() else { break };
            match file.and_then(|mut f| Ok((pass(&mut f, count)?, f))) {
                Ok((n, f)) if n == count => {
                    self.file = Some(Ok(f));
                    return 0;
                }
                Ok((n, _)) => count -= n,
                Err(e) => self.report(&e),
            }
            self.advance()
        }
        count
    }
}
/// Move at most `count` bytes forward in one file, without reading them where
/// that is sure to work. The kernel's own files give sizes that are not theirs,
/// so the last byte must be there.
fn pass(file: &mut File, count: u64) -> io::Result<u64> {
    let kind = file.metadata()?;
    if kind.is_file() {
        let at = file.stream_position()?;
        if count > 0 && count <= kind.len().saturating_sub(at) {
            file.seek(SeekFrom::Start(at + count - 1))?;
            if read(file, &mut [0])? == 1 {
                return Ok(count);
            }
            file.seek(SeekFrom::Start(at))?;
        }
    }
    if let (false, false, Ok(n)) = (kind.is_file(), file.is_terminal(), i64::try_from(count)) {
        if file.seek(SeekFrom::Current(n)).is_ok() {
            return Ok(count);
        }
    }
    io::copy(&mut file.take(count), &mut io::sink())
}
fn read(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    loop {
        match file.read(buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}
impl Read for Files<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while let Some(file) = self.file.take() {
            match file.and_then(|mut f| Ok((read(&mut f, buf)?, f))) {
                Ok((n, f)) if n > 0 || buf.is_empty() => {
                    self.file = Some(Ok(f));
                    return Ok(n);
                }
                Ok(_) => {}
                Err(e) => self.report(&e),
            }
            self.advance()
        }
        Ok(0)
    }
}

/// Return whether a closed standard input was reached.
fn dump(status: &Cell<u8>, p: bu_opt::Parsed<'_>, out: &mut impl Write) -> io::Result<bool> {
    let mut radix = "o".to_string();
    let mut width = None;
    let (mut skip, mut limit, mut verbose, mut big) = (0, u64::MAX, false, false);
    let mut strings = None;
    let mut formats = Vec::new();
    let mut traditional = false;
    let short_form = p.options.iter().all(|o| {
        matches!(
            o.name,
            "a" | "o1" | "c" | "u2" | "f4" | "d4" | "d8" | "o2" | "d2" | "x2"
        )
    });
    let mut operands = p.operands;
    for o in p.options {
        let v = o.value.unwrap_or_default().to_str().unwrap_or_default();
        match o.name {
            "traditional" => traditional = true,
            "address-radix" => {
                if !matches!(v, "d" | "o" | "x" | "n") {
                    return Err(io::Error::other("invalid address radix"));
                }
                radix = v.to_owned()
            }
            "format" => fields(v, &mut formats)?,
            "skip-bytes" => skip = number(v)?,
            "read-bytes" => limit = number(v)?,
            "endian" => {
                big = match v {
                    s if !s.is_empty() && "big".starts_with(s) => true,
                    s if !s.is_empty() && "little".starts_with(s) => false,
                    _ => return Err(io::Error::other("invalid byte order")),
                }
            }
            "strings" | "S" => strings = Some(if v.is_empty() { 3 } else { number(v)? as usize }),
            "width" => {
                width = Some(if o.value.is_none() {
                    32
                } else {
                    let Ok(n) = number(v) else {
                        let mut err = io::stderr().lock();
                        err.write_all(b"od: invalid -w argument '")?;
                        err.write_all(o.value.unwrap().as_encoded_bytes())?;
                        writeln!(err, "'")?;
                        status.set(1);
                        return Ok(false);
                    };
                    n as usize
                })
            }
            "output-duplicates" => verbose = true,
            kind => fields(kind, &mut formats)?,
        }
    }
    if strings.is_some() && !formats.is_empty() {
        return Err(io::Error::other(
            "cannot combine string and numeric formats",
        ));
    }
    if formats.is_empty() {
        fields("o2", &mut formats)?
    }
    let unit = formats.iter().map(|f| f.size).max().unwrap();
    let mut width = width.unwrap_or(16);
    if width == 0 {
        return Err(io::Error::other("invalid -w argument ‘0’"));
    }
    if width % unit != 0 {
        eprintln!("od: warning: invalid width {width}; using {unit} instead");
        width = unit
    }
    if width > 16 * 1024 * 1024 {
        return Err(io::Error::other("width too large"));
    }
    let line = formats
        .iter()
        .map(|f| (f.width() + 1) * unit / f.size)
        .max()
        .unwrap();
    let mut label = None;
    if traditional {
        if operands.len() > 3 {
            return Err(io::Error::other("too many operands"));
        }
        if operands.len() >= 2 && offset(operands[operands.len() - 2]).is_some() {
            label = offset(operands.last().unwrap());
            if label.is_some() {
                operands.pop();
            }
        }
        if let Some(n) = operands.last().and_then(|s| offset(s)) {
            skip = n;
            operands.pop();
        }
        if operands.len() > 1 {
            return Err(io::Error::other("invalid offset"));
        }
    } else if short_form && operands.len() <= 2 {
        if let Some(n) = operands
            .last()
            .filter(|s| operands.len() == 2 || s.as_encoded_bytes().starts_with(b"+"))
            .and_then(|s| offset(s))
        {
            skip = n;
            operands.pop();
        }
    }
    let display = |pos: u64| {
        let mut addr = address(&radix, pos);
        if let Some(base) = label {
            if !addr.is_empty() {
                addr.push(' ');
            }
            let n = base.wrapping_add(pos - skip);
            addr.push_str(&format!(
                "({})",
                address(if radix == "n" { "o" } else { &radix }, n)
            ));
        }
        addr
    };
    let mut files = Files::new(operands, status);
    if files.skip(skip) > 0 && files.opened {
        return Err(io::Error::other("cannot skip past end of combined input"));
    }
    let mut input = BufReader::new(files.by_ref().take(limit));
    let mut pos = skip;
    if let Some(min) = strings {
        let mut run = Vec::new();
        let mut buf = [0; 8192];
        loop {
            let n = input.read(&mut buf)?;
            for &b in &buf[..n] {
                if printable(b) {
                    run.push(b)
                } else {
                    if b == 0 && run.len() >= min {
                        if radix != "n" {
                            write!(out, "{} ", display(pos - run.len() as u64))?
                        }
                        out.write_all(&run)?;
                        writeln!(out)?
                    }
                    run.clear()
                }
                pos += 1
            }
            if n == 0 {
                if input.get_ref().limit() == 0 && run.len() >= min && !run.is_empty() {
                    if radix != "n" {
                        write!(out, "{} ", display(pos - run.len() as u64))?
                    }
                    out.write_all(&run)?;
                    writeln!(out)?
                }
                break;
            }
        }
        return Ok(files.closed);
    }
    let mut block = vec![0; width];
    let mut prev = Vec::new();
    let (mut row, mut value) = (Vec::new(), Vec::new());
    let mut repeat = false;
    loop {
        let mut n = 0;
        while n < width {
            let got = input.read(&mut block[n..])?;
            if got == 0 {
                break;
            }
            n += got
        }
        if n == 0 {
            break;
        }
        let data = &block[..n];
        if !verbose && prev == data {
            if !repeat {
                writeln!(out, "*")?
            }
            repeat = true
        } else {
            let addr = display(pos);
            for (i, f) in formats.iter().enumerate() {
                if i == 0 {
                    write!(out, "{addr}")?
                } else {
                    write!(out, "{:width$}", "", width = addr.len())?
                }
                let fields = unit / f.size;
                for (j, chunk) in data.chunks(f.size).enumerate() {
                    let col = (j % fields + 1) * line / fields - (j % fields) * line / fields;
                    value.clear();
                    f.render(chunk, big, &mut value);
                    let pad = col.saturating_sub(value.len());
                    row.resize(row.len() + pad, b' ');
                    row.extend_from_slice(&value);
                }
                out.write_all(&row)?;
                row.clear();
                if f.z {
                    let pad = (width - n.div_ceil(f.size) * f.size) * line / unit + 2;
                    write!(out, "{:pad$}>", "")?;
                    for &b in data {
                        out.write_all(&[if printable(b) { b } else { b'.' }])?
                    }
                    write!(out, "<")?
                }
                writeln!(out)?
            }
            repeat = false;
            prev.clear();
            prev.extend_from_slice(data)
        }
        pos += n as u64;
    }
    if (radix != "n" || label.is_some()) && files.opened {
        writeln!(out, "{}", display(pos))?
    }
    Ok(files.closed)
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let d = Diagnostics("od");
    let args = argv.skip(1).collect::<Vec<_>>();
    let p = match bu_opt::getopt_long(OPT, &args) {
        Ok(p) => p,
        Err(e) => return d.usage(e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return d.help(HELP, 0),
            "version" => return d.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    let status = Cell::new(0);
    let mut closed = false;
    let result = bu_sys::default_sigpipe().and_then(|()| {
        bu_diag::stdout(|out| {
            closed = dump(&status, p, out)?;
            Ok(())
        })
    });
    if closed {
        d.error("standard input: Bad file descriptor", 1);
        status.set(1)
    }
    d.finish(result, status.get())
}
