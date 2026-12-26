#![forbid(unsafe_code)]
use bu_bytes::find_byte;
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::AsFd,
    process::ExitCode,
};
const Z85: &[u8] =
    b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?&<>()[]{}@%$#";

const OPTIONS: &[Spec] = &[
    Spec::new("decode", Some('d'), Arg::Flag),
    Spec::new("ignore-garbage", Some('i'), Arg::Flag),
    Spec::new("wrap", Some('w'), Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    Spec::new("base64", None, Arg::Flag),
    Spec::new("base64url", None, Arg::Flag),
    Spec::new("base32", None, Arg::Flag),
    Spec::new("base32hex", None, Arg::Flag),
    Spec::new("base16", None, Arg::Flag),
    Spec::new("base2msbf", None, Arg::Flag),
    Spec::new("base2lsbf", None, Arg::Flag),
    Spec::new("z85", None, Arg::Flag),
    Spec::new("base58", None, Arg::Flag),
];

fn invalid() -> io::Error {
    io::Error::other("invalid input")
}

/// Encoded output, broken into lines of `wrap` characters unless that is 0.
struct Lines<'a, W> {
    out: &'a mut W,
    wrap: usize,
    column: usize,
    /// A block with its line breaks, kept to reuse its memory.
    block: Vec<u8>,
}
impl<W: Write> Lines<'_, W> {
    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        if self.wrap == 0 {
            return self.out.write_all(bytes);
        }
        self.block.clear();
        while !bytes.is_empty() {
            let n = bytes.len().min(self.wrap - self.column);
            self.block.extend_from_slice(&bytes[..n]);
            self.column += n;
            if self.column == self.wrap {
                self.block.push(b'\n');
                self.column = 0;
            }
            bytes = &bytes[n..];
        }
        self.out.write_all(&self.block)
    }
}

/// Encode whole groups of `FROM` bytes as `TO` characters. Return the number of bytes read.
fn encode<const FROM: usize, const TO: usize>(
    alphabet: &[u8],
    input: &[u8],
    out: &mut Vec<u8>,
) -> usize {
    let bits = 8 * FROM / TO;
    let mut table = [0; 64];
    table[..alphabet.len()].copy_from_slice(alphabet);
    let whole = input.len() / FROM * FROM;
    out.resize(whole / FROM * TO, 0);
    for (from, to) in input
        .chunks_exact(FROM)
        .zip(out.as_mut_slice().chunks_exact_mut(TO))
    {
        let group = from.iter().fold(0u64, |acc, &b| acc << 8 | u64::from(b));
        for (i, c) in to.iter_mut().enumerate() {
            let value = group >> (bits * (TO - 1 - i));
            *c = table[(value & ((1 << bits) - 1)) as usize & 63];
        }
    }
    whole
}

/// Encode whole groups of three bytes in base 64. The first 62 characters are
/// the letters and digits. Finding them without a table lets a processor do
/// many at once. Return the number of bytes read.
fn encode64(last: [u8; 2], input: &[u8], out: &mut Vec<u8>) -> usize {
    let groups = input.len() / 3;
    out.resize(groups * 4, 0);
    for (from, to) in input.chunks_exact(3).zip(out.chunks_exact_mut(4)) {
        to[0] = from[0] >> 2;
        to[1] = from[0] << 4 & 48 | from[1] >> 4;
        to[2] = from[1] << 2 & 60 | from[2] >> 6;
        to[3] = from[2] & 63;
    }
    for c in out.iter_mut() {
        let value = *c;
        // What to add for letters, small letters, digits, and the last two.
        let more = |from: u8, step: u8| if value >= from { step } else { 0 };
        *c = value
            .wrapping_add(b'A')
            .wrapping_add(more(26, 6))
            .wrapping_sub(more(52, 75))
            .wrapping_add(more(62, last[0].wrapping_sub(b'9' + 1)))
            .wrapping_add(more(63, last[1].wrapping_sub(last[0]).wrapping_sub(1)));
    }
    groups * 3
}

/// Decode whole groups of `FROM` characters as `TO` bytes, up to the first
/// group that holds anything else. Return the number of characters read.
fn decode<const FROM: usize, const TO: usize>(
    lookup: &[u8; 256],
    input: &[u8],
    out: &mut Vec<u8>,
) -> usize {
    let bits = 8 * TO / FROM;
    out.clear();
    let mut read = 0;
    for from in input.chunks_exact(FROM) {
        let (mut group, mut seen) = (0u64, 0);
        for &c in from {
            let value = lookup[c as usize];
            seen |= value;
            group = group << bits | u64::from(value);
        }
        if seen >= 128 {
            break;
        }
        let bytes = group.to_be_bytes();
        let mut to = [0; TO];
        to.copy_from_slice(&bytes[8 - TO..]);
        out.extend_from_slice(&to);
        read += FROM;
    }
    read
}

/// A one in each byte.
const ONES: u64 = u64::MAX / 255;

/// Convert the whole groups at the front of `input`. This is not generic, so
/// that it is compiled here, for speed, and not again in each caller's crate.
fn groups(
    alphabet: &[u8],
    lookup: Option<&[u8; 256]>,
    lsb: bool,
    input: &[u8],
    out: &mut Vec<u8>,
) -> usize {
    match (alphabet.len(), lookup) {
        (85, Some(lookup)) => {
            out.clear();
            for from in input.as_chunks::<5>().0 {
                let values = from.map(|c| lookup[usize::from(c)]);
                let group = values.iter().fold(0, |n, &v| n * 85 + u64::from(v));
                let Ok(group) = u32::try_from(group) else {
                    break;
                };
                if values.iter().fold(0, |seen, v| seen | v) >= 128 {
                    break;
                }
                out.extend_from_slice(&group.to_be_bytes());
            }
            out.len() / 4 * 5
        }
        (2, None) => {
            out.clear();
            // One bit in each of eight copies of the byte. Then what is not zero becomes one.
            const BITS: u64 = 0x8040_2010_0804_0201;
            let bits = if lsb { BITS } else { BITS.swap_bytes() };
            for &b in input {
                let one_each = ONES * u64::from(b) & bits;
                let digits = ((one_each + ONES * 127) >> 7 & ONES) + ONES * 48;
                out.extend_from_slice(&digits.to_le_bytes());
            }
            input.len()
        }
        (2, Some(_)) => {
            out.clear();
            let digits = input.as_chunks::<8>().0.iter();
            // The digits of a byte differ from zeros in the last bit alone.
            let digits = digits.take_while(|d| u64::from_ne_bytes(**d) & !ONES == ONES * 48);
            for digits in digits {
                let byte = digits.iter().fold(0, |b, d| b << 1 | d & 1);
                out.push(if lsb { byte.reverse_bits() } else { byte });
            }
            out.len() * 8
        }
        (64, None) => encode64([alphabet[62], alphabet[63]], input, out),
        (32, None) => encode::<5, 8>(alphabet, input, out),
        (16, None) => encode::<1, 2>(alphabet, input, out),
        (64, Some(lookup)) => decode::<4, 3>(lookup, input, out),
        (32, Some(lookup)) => decode::<8, 5>(lookup, input, out),
        (16, Some(lookup)) => match decode::<8, 4>(lookup, input, out) {
            0 => decode::<2, 1>(lookup, input, out),
            read => read,
        },
        _ => 0,
    }
}

/// How much text the original encodes at a time.
const PIECE: usize = 30 * 1024;

/// Encode in base 85. Nothing comes out of a piece whose length is wrong.
fn encode_z85(mut input: impl Read, lines: &mut Lines<impl Write>) -> io::Result<()> {
    let mut piece = Vec::with_capacity(PIECE);
    let mut text = Vec::new();
    loop {
        piece.clear();
        input.by_ref().take(PIECE as u64).read_to_end(&mut piece)?;
        if piece.is_empty() {
            return Ok(());
        }
        let (groups, rest) = piece.as_chunks::<4>();
        if !rest.is_empty() {
            let text = "invalid input (length must be multiple of 4 characters)";
            return Err(io::Error::other(text));
        }
        text.clear();
        for group in groups {
            let mut value = u32::from_be_bytes(*group);
            let mut digits = [0; 5];
            for digit in digits.iter_mut().rev() {
                *digit = Z85[(value % 85) as usize];
                value /= 85;
            }
            text.extend_from_slice(&digits);
        }
        lines.put(&text)?;
        // The input has ended. A terminal would wait for more.
        if piece.len() < PIECE {
            return Ok(());
        }
    }
}

/// Ten digits of base 58, which is as many as 64 bits hold.
const TEN: u64 = 58u64.pow(10);

/// Divide a number, given as its high and low half, by [`TEN`]. The high half is less than that,
/// so the quotient fits. A processor has no quick way to divide 128 bits, so this multiplies by
/// the inverse: algorithm 4 of Möller and Granlund, "Improved division by invariant integers"
/// (IEEE Transactions on Computers, 2011).
#[inline(always)]
fn by_ten(high: u64, low: u64) -> (u64, u64) {
    const SHIFT: u32 = TEN.leading_zeros();
    const DIVISOR: u64 = TEN << SHIFT;
    const INVERSE: u64 = (u128::MAX / DIVISOR as u128 - (1 << 64)) as u64;
    let (high, low) = (high << SHIFT | low >> (64 - SHIFT), low << SHIFT);
    let value = u128::from(high) << 64 | u128::from(low);
    let guess = u128::from(INVERSE) * u128::from(high) + value;
    let mut quotient = ((guess >> 64) as u64).wrapping_add(1);
    let mut rest = low.wrapping_sub(quotient.wrapping_mul(DIVISOR));
    if rest > guess as u64 {
        quotient = quotient.wrapping_sub(1);
        rest = rest.wrapping_add(DIVISOR);
    }
    if rest >= DIVISOR {
        quotient = quotient.wrapping_add(1);
        rest -= DIVISOR;
    }
    (quotient, rest >> SHIFT)
}

/// The number that a text in base 58, or the bytes that become one, stand for. The base has no
/// groups that can be converted alone, so the time grows with the square of the length.
struct Number {
    /// Whether bytes come out, and not digits of base 58.
    decode: bool,
    /// Eight bytes or ten digits in each, with the last ones first.
    parts: Vec<u64>,
    /// Ten digits or eight bytes in each, which came in and are not in the parts yet. One
    /// pass over the parts takes all of them, and most of its work is done side by side.
    groups: [u64; 4],
    full: usize,
    /// The start of the next group, and by how much it moves the parts up.
    group: u64,
    scale: u128,
}
impl Number {
    fn new(decode: bool) -> Self {
        Self {
            decode,
            parts: Vec::new(),
            groups: [0; 4],
            full: 0,
            group: 0,
            scale: 1,
        }
    }
    fn is_zero(&self) -> bool {
        self.parts.is_empty() && self.full == 0 && self.group == 0
    }
    fn push(&mut self, digit: u8) {
        let (base, full) = match self.decode {
            true => (58, u128::from(TEN)),
            false => (256, 1 << 64),
        };
        self.group = self.group * base + u64::from(digit);
        self.scale *= u128::from(base);
        if self.scale == full {
            self.groups[self.full] = std::mem::take(&mut self.group);
            self.scale = 1;
            self.full += 1;
            if self.full == self.groups.len() {
                self.gather()
            }
        }
    }
    /// Move the full groups into the parts.
    fn gather(&mut self) {
        let carries = &mut self.groups[..std::mem::take(&mut self.full)];
        if self.decode {
            carry(&mut self.parts, carries, |part, low| {
                let value = u128::from(part) * u128::from(TEN) + u128::from(low);
                ((value >> 64) as u64, value as u64)
            })
        } else {
            carry(&mut self.parts, carries, by_ten)
        }
    }
    /// The digits in the other base, without zeros before them.
    fn digits(mut self) -> Vec<u8> {
        self.gather();
        let whole = if self.decode {
            1 << 64
        } else {
            u128::from(TEN)
        };
        carry(&mut self.parts, &mut [self.group], |part, low| {
            let value = u128::from(part) * self.scale + u128::from(low);
            ((value / whole) as u64, (value % whole) as u64)
        });
        let (base, count) = if self.decode { (256, 8) } else { (58, 10) };
        let mut digits = Vec::with_capacity(self.parts.len() * count);
        for mut part in self.parts {
            for _ in 0..count {
                digits.push((part % base) as u8);
                part /= base
            }
        }
        while digits.last() == Some(&0) {
            digits.pop();
        }
        digits.reverse();
        digits
    }
}

/// Put each group below the parts in turn. A step takes a part and what is carried to it, and
/// gives what is carried on and the new part.
#[inline(always)]
fn carry(parts: &mut Vec<u64>, groups: &mut [u64], step: impl Fn(u64, u64) -> (u64, u64)) {
    let pass = |part: &mut u64, groups: &mut [u64]| {
        for group in groups {
            (*group, *part) = step(*part, *group)
        }
    };
    for part in &mut *parts {
        pass(part, groups)
    }
    while groups.iter().any(|&group| group != 0) {
        let mut part = 0;
        pass(&mut part, groups);
        parts.push(part)
    }
}

/// Take the ends of lines out of a text. Return its length without them.
fn join_lines(text: &mut [u8]) -> usize {
    let mut end = find_byte(text, b'\n').unwrap_or(text.len());
    let mut start = end + 1;
    while start < text.len() {
        let len = find_byte(&text[start..], b'\n').unwrap_or(text.len() - start);
        text.copy_within(start..start + len, end);
        end += len;
        start += len + 1;
    }
    end
}

struct Codec<'a> {
    name: &'a str,
    decode: bool,
    ignore: bool,
    wrap: usize,
}

impl Codec<'_> {
    fn convert(&self, mut input: impl Read, out: &mut impl Write) -> io::Result<()> {
        let alphabet: &[u8] = match self.name {
            "base64" => b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/",
            "base64url" => b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_",
            "base32" => b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567",
            "base32hex" => b"0123456789ABCDEFGHIJKLMNOPQRSTUV",
            "base16" => b"0123456789ABCDEF",
            "base58" => b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz",
            "z85" => Z85,
            _ => b"01",
        };
        let mut lookup = [255; 256];
        for (i, b) in alphabet.iter().enumerate() {
            lookup[*b as usize] = i as u8;
            if self.name == "base16" {
                lookup[b.to_ascii_lowercase() as usize] = i as u8;
            }
        }
        let mut lines = Lines {
            out,
            wrap: if self.decode { 0 } else { self.wrap },
            column: 0,
            block: Vec::new(),
        };
        if self.name == "z85" && !self.decode {
            encode_z85(input, &mut lines)?;
            if lines.column != 0 {
                lines.out.write_all(b"\n")?
            }
            return Ok(());
        }
        let mut acc = 0u64;
        let mut bits = 0;
        let mut count = 0usize;
        let mut padding = 0;
        let step = alphabet.len().ilog2();
        let group = match step {
            6 => 4,
            5 => 8,
            _ => 1,
        };
        let lsb = self.name == "base2lsbf";
        let mut number = Number::new(self.decode);
        // Whole groups take a short path. The loop below does the rest:
        // line breaks, padding, damage, groups cut by a read, and other bases.
        let mut block = Vec::new();
        let mut buf = vec![0; 24 * 1024];
        let mut chunk = 0..0;
        // What a group of base32 gave so far. Input that ends in its padding takes it back,
        // but with a newline after that padding, the rest of it can be missing. A damaged
        // group is read to its end to know that: this many characters of it so far, and
        // whether it is cut short after its padding.
        let mut held = Vec::new();
        let (mut damaged, mut misplaced, mut newline) = (false, false, false);
        let (mut place, mut ends_padded) = (0, false);
        loop {
            if chunk.is_empty() {
                let size = match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e),
                };
                chunk = 0..size;
                if self.decode {
                    newline = buf[size - 1] == b'\n' && !self.ignore;
                    chunk.end = join_lines(&mut buf[..size]);
                    if chunk.is_empty() {
                        continue;
                    }
                }
                // The original looks for these two before it decodes anything.
                let other = |b: &u8| matches!(b, b'+' | b'/');
                if self.decode
                    && !self.ignore
                    && self.name == "base64url"
                    && buf[chunk.clone()].iter().any(other)
                {
                    return Err(invalid());
                }
            }
            let is_aligned = bits == 0 && (count == 0 || self.name != "z85");
            if is_aligned && padding == 0 && !damaged {
                let rest = &buf[chunk.clone()];
                let lookup = self.decode.then_some(&lookup);
                let read = groups(alphabet, lookup, lsb, rest, &mut block);
                if read != 0 {
                    lines.put(&block)?;
                    chunk.start += read;
                    continue;
                }
            }
            let mut b = buf[chunk.start];
            chunk.start += 1;
            if self.decode {
                if damaged {
                    if b == b'=' || !self.ignore || lookup[b as usize] != 255 {
                        place += 1;
                        ends_padded = b == b'=';
                    }
                    if place == group {
                        ends_padded = false;
                        newline = false;
                        break;
                    }
                    continue;
                }
                if b == b'=' && matches!(alphabet.len(), 32 | 64) {
                    if padding == 0 && (bits >= step || bits == 0 || acc != 0) {
                        misplaced = true;
                    }
                    padding += 1;
                    let ends = (count + padding) % group == 0;
                    if misplaced && (ends || step != 5) {
                        ends_padded = false;
                        newline = false;
                        damaged = true;
                        break;
                    }
                    if ends {
                        lines.put(&std::mem::take(&mut held))?;
                        padding = 0;
                        bits = 0;
                        acc = 0;
                        count = 0
                    }
                    continue;
                }
                // Padding is no garbage, not even where the encoding has none.
                let is_padding = b == b'=';
                b = lookup[b as usize];
                if b == 255 && self.ignore && !is_padding {
                    continue;
                }
                if b == 255 || padding != 0 {
                    damaged = true;
                    place = count % group + padding + 1;
                    if step != 5 || place == group {
                        newline = false;
                        break;
                    }
                    continue;
                }
            } else if lsb {
                b = b.reverse_bits()
            }
            count += 1;
            match self.name {
                "base58" => {
                    if b == 0 && number.is_zero() {
                        lines.put(&[if self.decode { 0 } else { alphabet[0] }])?;
                        continue;
                    }
                    number.push(b);
                }
                "z85" => {
                    acc = acc * 85 + u64::from(b);
                    if count == 5 {
                        let group = u32::try_from(acc).map_err(|_| invalid())?;
                        lines.put(&group.to_be_bytes())?;
                        acc = 0;
                        count = 0;
                    }
                }
                _ => {
                    let (take, give) = if self.decode { (step, 8) } else { (8, step) };
                    acc = (acc << take) | u64::from(b);
                    bits += take;
                    while bits >= give {
                        bits -= give;
                        let x = (acc >> bits) as u8;
                        acc &= (1 << bits) - 1;
                        if self.decode && step == 5 {
                            held.push(x);
                            continue;
                        }
                        lines.put(&[if self.decode {
                            if lsb {
                                x.reverse_bits()
                            } else {
                                x
                            }
                        } else {
                            alphabet[x as usize]
                        }])?;
                    }
                    if bits == 0 {
                        lines.put(&std::mem::take(&mut held))?;
                    }
                }
            }
        }
        if newline && padding != 0 {
            damaged |= misplaced;
            padding = 0;
        }
        if damaged && !(ends_padded && !newline) || !damaged && padding == 0 {
            lines.put(&held)?;
        }
        if damaged {
            return Err(invalid());
        }
        match self.name {
            "base58" => {
                let mut digits = number.digits();
                if !self.decode {
                    for digit in &mut digits {
                        *digit = alphabet[usize::from(*digit)]
                    }
                }
                lines.put(&digits)?
            }
            "z85" if count != 0 => return Err(invalid()),
            _ if self.decode => {
                // Bits that make no byte must be zero, with or without padding.
                if padding != 0 || bits >= step || acc != 0 || (step < 5 && bits != 0) {
                    return Err(invalid());
                }
            }
            _ if bits > 0 => {
                lines.put(&[alphabet[(acc << (step - bits)) as usize]])?;
                let symbols = (count % (group * step as usize / 8) * 8).div_ceil(step as usize);
                for _ in symbols..group {
                    lines.put(b"=")?
                }
            }
            _ => (),
        }
        if lines.column != 0 {
            lines.out.write_all(b"\n")?
        }
        Ok(())
    }
}

const BASE64: Codec<'static> = Codec {
    name: "base64",
    decode: false,
    ignore: false,
    wrap: 0,
};

/// Write a padded base64 field without line breaks.
pub fn write_base64(bytes: &[u8], out: &mut impl Write) -> io::Result<()> {
    BASE64.convert(bytes, out)
}

/// Decode one canonical field. The streaming decoder also accepts line
/// breaks and concatenated groups, so compare with the unwrapped encoding.
pub fn decode_base64(field: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    Codec {
        decode: true,
        ..BASE64
    }
    .convert(field, &mut bytes)
    .ok()?;
    let mut canonical = Vec::new();
    write_base64(&bytes, &mut canonical).ok()?;
    (canonical == field).then_some(bytes)
}

/// A source whose failures say that they come from reading.
struct Source(File);
impl Source {
    /// Standard input itself. Std reports one that it cannot read as empty.
    fn stdin() -> io::Result<Self> {
        bu_sys::stdin()
            .and_then(|f| f.as_fd().try_clone_to_owned())
            .map(|f| Self(f.into()))
            .map_err(Self::failure)
    }
    fn failure(e: io::Error) -> io::Error {
        io::Error::other(format!("read error: {}", bu_diag::file_error(&e)))
    }
}
impl Read for Source {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                result => return result.map_err(Self::failure),
            }
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("basenc", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &str,
    version: &str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    bu_sys::restore_sigpipe();
    let diag = Diagnostics(name);
    let args = argv.skip(1).collect::<Vec<_>>();
    let parsed = match bu_opt::getopt_long(
        if name == "basenc" {
            OPTIONS
        } else {
            &OPTIONS[..5]
        },
        &args,
    ) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    let mut c = Codec {
        name,
        decode: false,
        ignore: false,
        wrap: 76,
    };
    let choices = if name == "basenc" {
        "Select --base64, --base64url, --base32, --base32hex, --base16,\n--base2msbf, --base2lsbf, --base58 or --z85.\n"
    } else {
        ""
    };
    let help = format!(
        "Usage: {name} [OPTION]... [FILE]
{choices}Encode standard input or FILE. Use -d to decode, -i to discard noise and
-w N to wrap at N columns (0 disables wrapping).
"
    );
    for o in parsed.options {
        match o.name {
            "help" => return diag.help(&help, 0),
            "version" => return diag.version(version, 0),
            "decode" => c.decode = true,
            "ignore-garbage" => c.ignore = true,
            "wrap" => {
                let value = o.value.unwrap_or_default();
                let digits = value.to_str().unwrap_or_default().trim_ascii_start();
                let digits = digits.strip_prefix('+').unwrap_or(digits);
                if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                    let value = bu_diag::option_value(value);
                    return diag.error(format!("invalid wrap size: ‘{value}’"), 1);
                }
                // A line longer than any is not broken at all, as with 0.
                c.wrap = digits.parse::<isize>().map_or(0, isize::unsigned_abs)
            }
            s => c.name = s,
        }
    }
    if c.name == "basenc" {
        return diag.usage("missing encoding type", 1);
    }
    if parsed.operands.len() > 1 {
        return diag.usage(
            format!("extra operand {}", bu_quote::locale(parsed.operands[1])),
            1,
        );
    }
    diag.finish(
        bu_diag::stdout(|out| {
            let result = match parsed.operands.first() {
                Some(f) if *f != "-" => {
                    let file = File::open(f).map_err(|e| {
                        io::Error::other(format!(
                            "{}: {}",
                            bu_diag::input_name(f),
                            bu_diag::file_error(&e)
                        ))
                    })?;
                    c.convert(Source(file), out)
                }
                _ => c.convert(Source::stdin()?, out),
            };
            out.flush()?;
            result
        }),
        0,
    )
}

/// A terminal gives more after the end that was typed.
#[cfg(test)]
struct Typed(Vec<&'static [u8]>);
#[cfg(test)]
impl Read for Typed {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.pop().expect("the end was read").read(buf)
    }
}
#[test]
fn the_end_of_an_input_is_read_once() {
    let mut out = Vec::new();
    let mut lines = Lines {
        out: &mut out,
        wrap: 0,
        column: 0,
        block: Vec::new(),
    };
    encode_z85(Typed(vec![b"", b"abc\n"]), &mut lines).unwrap();
    assert_eq!(out.len(), 5);
}

/// Base 58 is worked out in groups. This does the same by single digits.
#[test]
fn base58_is_the_number_that_the_bytes_make() {
    let convert = |text: &[u8], decode| {
        let mut out = Vec::new();
        let codec = Codec {
            name: "base58",
            decode,
            ..BASE64
        };
        codec.convert(text, &mut out).unwrap();
        out
    };
    let alphabet = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";
    // The largest digits, and others. 32 bytes, and 40 digits, are worked out in one pass.
    for size in (0..70).chain([500]) {
        for start in [0, 1, 255] {
            let bytes: Vec<u8> = (0..size)
                .map(|i| {
                    if start == 255 {
                        255
                    } else {
                        (i * i * 7) as u8 * start
                    }
                })
                .collect();
            let zeros = bytes.iter().take_while(|b| **b == 0).count();
            let mut digits = Vec::new();
            for &b in &bytes[zeros..] {
                let mut carry = u32::from(b);
                for digit in &mut digits {
                    carry += *digit * 256;
                    *digit = carry % 58;
                    carry /= 58;
                }
                while carry != 0 {
                    digits.push(carry % 58);
                    carry /= 58;
                }
            }
            digits.extend(std::iter::repeat_n(0, zeros));
            let text: Vec<u8> = digits.iter().rev().map(|&d| alphabet[d as usize]).collect();
            assert_eq!(convert(&bytes, false), text, "{size} bytes");
            assert_eq!(convert(&text, true), bytes, "{size} bytes");
        }
    }
}
