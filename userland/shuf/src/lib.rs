#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = r#"Usage: shuf [OPTION]... [FILE]
Choose records without replacement, in random order.
  -e use operands as records   -i LO-HI sample an inclusive integer range
  -n N limit output   -r sample with replacement   -z use NUL records
  -o FILE write to FILE   --random-source=FILE draw bytes from FILE
  --help  Show usage     --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("echo", Some('e'), Arg::Flag),
    Spec::new("input-range", Some('i'), Arg::Required),
    Spec::new("head-count", Some('n'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("random-source", None, Arg::Required),
    Spec::new("repeat", Some('r'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("shuf");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => status.into(),
        Err(e) if e.kind() == io::ErrorKind::InvalidInput && e.get_ref().is_some() => {
            diag.usage(bu_diag::file_error(&e), 1)
        }
        Err(e) => diag.error(e, 1),
    }
}

/// An error that points to the help.
fn misused(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

use bu_sys::{ScratchFile, Signal, SignalSet};
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::num::IntErrorKind;
use std::ops::Range;
use std::os::fd::AsFd;
use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

/// An input up to this size is read as a whole.
const SMALL: u64 = 8 << 20;

struct Source<'a>(&'a std::ffi::OsStr, Option<File>);
impl Source<'_> {
    fn open(&self) -> io::Result<File> {
        File::open(self.0).map_err(|e| bu_diag::labeled(bu_diag::input_name(self.0), e))
    }
}
impl Read for Source<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let name = bu_quote::locale(self.0);
        if self.1.is_none() {
            self.1 = Some(self.open()?);
        }
        match self.1.as_mut().unwrap().read(buf) {
            Ok(0) => Err(io::Error::other(format!("{name}: end of file"))),
            read => read.map_err(|e| bu_diag::labeled(format!("{name}: read error"), e)),
        }
    }
}
struct Pool;
impl Read for Pool {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        bu_sys::random_bytes(b).map_err(|_| io::Error::other("cannot obtain random bytes"))
    }
}

struct Draw<'a> {
    source: BufReader<Box<dyn Read + 'a>>,
    value: u128,
    span: u128,
}
impl Draw<'_> {
    /// A number below `n`.
    fn below(&mut self, n: usize) -> io::Result<usize> {
        // Up to here the span stays within 64 bits, whose divisions are much quicker.
        const NARROW: usize = 1 << 56;
        let (Ok(mut value), Ok(mut span)) = (u64::try_from(self.value), u64::try_from(self.span))
        else {
            return self.wide(n);
        };
        if n > NARROW {
            return self.wide(n);
        }
        let n = n as u64;
        loop {
            while span < n {
                value = value * 256 + u64::from(self.byte()?);
                span *= 256;
            }
            let (rounds, turn) = (span / n, value / n);
            if turn < rounds {
                (self.value, self.span) = (turn.into(), rounds.into());
                return Ok((value - turn * n) as usize);
            }
            span -= rounds * n;
            value -= rounds * n;
        }
    }
    #[inline]
    fn byte(&mut self) -> io::Result<u8> {
        if let Some(&byte) = self.source.buffer().first() {
            self.source.consume(1);
            return Ok(byte);
        }
        let mut byte = [0];
        self.source.read_exact(&mut byte)?;
        Ok(byte[0])
    }
    // Keep the unused quotient and recycle even the incomplete last interval.
    fn wide(&mut self, n: usize) -> io::Result<usize> {
        let n = n as u128;
        loop {
            while self.span < n {
                // Append the new byte below the retained high digits.
                self.value = self.value * 256 + u128::from(self.byte()?);
                self.span *= 256;
            }
            let limit = self.span - self.span % n;
            if self.value < limit {
                let pick = self.value % n;
                self.value /= n;
                self.span = limit / n;
                return Ok(pick as usize);
            }
            self.span -= limit;
            self.value -= limit;
        }
    }
}
/// The records of the input, each with its end.
#[derive(Default)]
struct Records {
    data: Vec<u8>,
    /// Where each record is in the data.
    places: Vec<Range<usize>>,
}
impl Records {
    fn push(&mut self, record: &[u8], end: u8) {
        let start = self.data.len();
        self.data.extend_from_slice(record);
        self.data.push(end);
        self.places.push(start..self.data.len());
    }
    fn split(mut data: Vec<u8>, end: u8) -> Self {
        if data.last().is_some_and(|&last| last != end) {
            data.push(end);
        }
        let mut places = Vec::with_capacity(bu_bytes::count_byte(&data, end));
        let mut start = 0;
        while let Some(length) = bu_bytes::find_byte(&data[start..], end) {
            places.push(start..start + length + 1);
            start += length + 1;
        }
        Self { data, places }
    }
    fn get(&self, index: usize) -> &[u8] {
        &self.data[self.places[index].clone()]
    }
}

/// Draw from the records of a large file as if all of them were kept, but keep only those that
/// are drawn: the file is read once to count its records, and once more for those. `None` when
/// as many are asked for as there are, or more.
fn sample(mut file: &File, wanted: usize, end: u8, draw: &mut Draw<'_>) -> io::Result<Option<Records>> {
    let reading = |e| bu_diag::labeled("read error", e);
    let start = file.stream_position().map_err(reading)?;
    let mut input = BufReader::with_capacity(bu_io::PIECE, file);
    let (mut size, mut last) = (0, end);
    loop {
        let block = input.fill_buf().map_err(reading)?;
        let Some(&byte) = block.last() else { break };
        (size, last) = (size + bu_bytes::count_byte(block, end), byte);
        let length = block.len();
        input.consume(length);
    }
    size += usize::from(last != end);
    file.seek(SeekFrom::Start(start)).map_err(reading)?;
    if wanted >= size {
        return Ok(None);
    }
    // The number of each record that is drawn, and where it goes.
    let mut drawn = Vec::with_capacity(wanted);
    for place in 0..wanted {
        drawn.push((draw.below(size)?, place));
    }
    drawn.sort_unstable();
    let mut input = BufReader::with_capacity(bu_io::PIECE, file);
    let mut records = Records::default();
    records.places.resize(wanted, 0..0);
    let (mut at, mut kept) = (0, 0..0);
    for (number, place) in drawn {
        while at < number {
            input.skip_until(end).map_err(reading)?;
            at += 1;
        }
        if at == number {
            let from = records.data.len();
            input.read_until(end, &mut records.data).map_err(reading)?;
            if records.data.len() == from {
                return Err(reading(io::Error::other("the file changed")));
            }
            if records.data.last() != Some(&end) {
                records.data.push(end);
            }
            (at, kept) = (at + 1, from..records.data.len());
        }
        records.places[place] = kept.clone();
    }
    Ok(Some(records))
}

/// Whether the output is the regular file that the records come from.
fn is_itself(input: Option<&OsStr>, output: &OsStr) -> bool {
    let place = |file: io::Result<Metadata>| {
        let file = file.ok().filter(Metadata::is_file)?;
        Some((file.dev(), file.ino()))
    };
    let input = match input {
        Some(path) if path != "-" => std::fs::metadata(path),
        _ => match io::stdin().as_fd().try_clone_to_owned() {
            Ok(file) => File::from(file).metadata(),
            Err(e) => Err(e),
        },
    };
    let input = place(input);
    input.is_some() && input == place(std::fs::metadata(output))
}

/// Put the records in the place of those that the file held. They are nowhere else, so the
/// whole result is in a scratch file from the first byte that goes over them until the last.
/// A signal that ends the program waits as long, and after an error the scratch file stays.
fn replace(path: &OsStr, data: &[u8]) -> io::Result<()> {
    let named = |e| bu_diag::labeled(bu_diag::input_name(path), e);
    let mut file = File::options().write(true).open(path).map_err(named)?;
    let mut random = [0; 8];
    bu_sys::random_bytes(&mut random)?;
    let name = format!("shuf.{:016x}", u64::from_ne_bytes(random));
    let (scratch, mut whole) = ScratchFile::create(std::env::temp_dir().join(name))
        .map_err(|e| bu_diag::labeled("cannot create temporary file", e))?;
    whole
        .write_all(data)
        .map_err(|e| bu_diag::labeled("cannot write temporary file", e))?;
    let mut held = SignalSet::default();
    // These would remove the scratch file.
    for signal in [
        Signal::HUP,
        Signal::INT,
        Signal::QUIT,
        Signal::TERM,
        Signal::ALRM,
        Signal::PIPE,
        Signal::XCPU,
        Signal::XFSZ,
    ] {
        held.insert(signal);
    }
    let usual = held.block()?;
    let mut write = || {
        file.write_all(data)?;
        file.set_len(data.len() as u64)
    };
    let placed = write().or_else(|e| {
        let name = bu_quote::diagnostic(scratch.path());
        scratch.keep()?;
        bu_sys::eprintln!("shuf: the whole result is in {name}");
        Err(named(e))
    });
    usual.restore()?;
    placed
}

/// What is left to do when the records are there.
struct Emit<'a> {
    lines: Records,
    /// The first number of a range, and how many it has.
    range: Option<(usize, usize)>,
    size: usize,
    /// How many records there were, when they are more than those that were kept.
    population: usize,
    wanted: usize,
    repeat: bool,
    end: u8,
    draw: Draw<'a>,
}
impl Emit<'_> {
    fn run(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.repeat {
            return self.repeated(out);
        }
        let count = self.wanted.min(self.size);
        let Some((low, size)) = self.range else {
            for i in 0..count {
                out.write_all(self.lines.get(i))?;
            }
            return Ok(());
        };
        // All numbers are there for a range of which much is asked. Of a huge one, only
        // those that moved are.
        if size / 16 <= count && size <= 1 << 32 {
            let mut numbers: Vec<usize> = (0..size).collect();
            for i in 0..count {
                numbers.swap(i, i + self.draw.below(size - i)?);
            }
            for number in &numbers[..count] {
                self.number(low + number, out)?;
            }
            return Ok(());
        }
        let mut moved = HashMap::<usize, usize>::new();
        for i in 0..count {
            let j = i + self.draw.below(size - i)?;
            let here = moved.remove(&i).unwrap_or(i);
            let index = if j == i {
                here
            } else {
                moved.insert(j, here).unwrap_or(j)
            };
            self.number(low + index, out)?;
        }
        Ok(())
    }
    fn repeated(&mut self, out: &mut impl Write) -> io::Result<()> {
        let mut count = 0;
        // Each record that is drawn for the first time is the next of those that were kept,
        // which are in random order, and are as many as there are draws.
        let sampled = self.population > self.size;
        let mut drawn = HashMap::<usize, usize>::new();
        while self.wanted == usize::MAX || count < self.wanted {
            let mut index = self.draw.below(self.size.max(self.population))?;
            if sampled {
                let next = drawn.len();
                index = *drawn.entry(index).or_insert(next);
            }
            match self.range {
                Some((low, _)) => self.number(low + index, out)?,
                None => out.write_all(self.lines.get(index))?,
            }
            count += usize::from(self.wanted != usize::MAX);
        }
        Ok(())
    }
    fn number(&self, mut number: usize, out: &mut impl Write) -> io::Result<()> {
        let mut text = [self.end; 24];
        let mut start = text.len() - 1;
        loop {
            start -= 1;
            text[start] = b'0' + (number % 10) as u8;
            number /= 10;
            if number == 0 {
                return out.write_all(&text[start..]);
            }
        }
    }
}

fn run(p: bu_opt::Parsed) -> io::Result<u8> {
    let mut range = None;
    let mut echo = false;
    let mut repeat = false;
    let mut limit = None;
    let mut output = None;
    let mut random_path = None;
    let mut end = b'\n';
    for o in p.options {
        let arg = || o.value.unwrap().to_str().unwrap_or_default();
        match o.name {
            "echo" => echo = true,
            "repeat" => repeat = true,
            "zero-terminated" => end = 0,
            "output" if output.is_some_and(|old| old != o.value.unwrap()) => {
                return Err(io::Error::other("multiple output files specified"));
            }
            "output" => output = o.value,
            "head-count" => {
                let n = match arg().parse::<usize>() {
                    Ok(n) => n,
                    Err(e) if *e.kind() == IntErrorKind::PosOverflow => usize::MAX,
                    Err(_) => {
                        let value = bu_quote::locale(o.value.unwrap());
                        return Err(io::Error::other(format!("invalid line count: {value}")));
                    }
                };
                limit = Some(limit.unwrap_or(n).min(n))
            }
            "input-range" if range.is_some() => {
                return Err(io::Error::other("multiple -i options specified"));
            }
            "input-range" => {
                let bad = || {
                    io::Error::other(format!(
                        "invalid input range: ‘{}’",
                        bu_diag::option_value(o.value.unwrap())
                    ))
                };
                let text = arg();
                let (lo, hi) = text.split_once('-').ok_or_else(bad)?;
                let lo = lo.parse::<usize>().map_err(|_| bad())?;
                let hi = hi.parse::<usize>().map_err(|_| bad())?;
                let size =
                    usize::try_from((hi as u128 + 1).checked_sub(lo as u128).ok_or_else(bad)?)
                        .map_err(|_| bad())?;
                range = Some((lo, size))
            }
            "random-source" if random_path.is_some_and(|old| old != o.value.unwrap()) => {
                return Err(io::Error::other("multiple random sources specified"));
            }
            "random-source" => random_path = o.value,
            _ => {}
        }
    }
    if echo && range.is_some() {
        return Err(misused("cannot combine -e and -i options".into()));
    }
    if !echo && p.operands.len() > usize::from(range.is_none()) {
        let extra = p.operands[usize::from(range.is_none())];
        return Err(misused(format!(
            "extra operand {}",
            bu_quote::locale(extra)
        )));
    }
    let source: Box<dyn Read + '_> = if let Some(path) = random_path {
        Box::new(Source(path, None))
    } else {
        Box::new(Pool)
    };
    let mut draw = Draw {
        source: BufReader::new(source),
        value: 0,
        span: 1,
    };
    let mut lines = Records::default();
    let mut population = 0;
    let mut sampled = None;
    // Whether the records are the draws themselves.
    let mut drawn = false;
    if echo {
        for operand in &p.operands {
            lines.push(operand.as_bytes(), end);
        }
    } else if range.is_none() && limit != Some(0) {
        let mut capacity = limit.unwrap_or(usize::MAX);
        let reading = |e| bu_diag::labeled("read error", e);
        // A file that can be read twice needs no reservoir.
        let mut twice = |file: &File, capacity: &mut usize| {
            let large = file.metadata().is_ok_and(|m| m.is_file() && m.len() > SMALL);
            if repeat && *capacity != usize::MAX && large {
                sampled = sample(file, *capacity, end, &mut draw)?;
                *capacity = usize::MAX;
            }
            Ok::<_, io::Error>(())
        };
        let mut input: Box<dyn BufRead> = match p.operands.first() {
            Some(&path) if path != "-" => {
                let file = File::open(path);
                let file = file.map_err(|e| bu_diag::labeled(bu_diag::input_name(path), e))?;
                // Small files can use the partial shuffle below. A short seed
                // then pays for K draws instead of one per remaining record.
                if file
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() <= SMALL)
                {
                    capacity = usize::MAX;
                }
                twice(&file, &mut capacity)?;
                Box::new(BufReader::with_capacity(bu_io::PIECE, file))
            }
            _ => {
                if let Ok(file) = io::stdin().as_fd().try_clone_to_owned() {
                    twice(&File::from(file), &mut capacity)?;
                }
                bu_io::stdin().map_err(reading)?
            }
        };
        if repeat && capacity != usize::MAX {
            // With all records there, the draws are those of the original.
            let mut data = Vec::new();
            input.by_ref().take(SMALL + 1).read_to_end(&mut data).map_err(reading)?;
            // That was the end then. A terminal would go on after it if it were asked again.
            let start = io::Cursor::new(data);
            input = if start.get_ref().len() as u64 <= SMALL {
                capacity = usize::MAX;
                Box::new(start)
            } else {
                Box::new(start.chain(input))
            };
        }
        if let Some(records) = sampled.take() {
            lines = records;
            drawn = true;
        } else if capacity == usize::MAX {
            let mut data = Vec::new();
            input.read_to_end(&mut data).map_err(reading)?;
            lines = Records::split(data, end);
        } else {
            // Each of the first N records survives with probability K/N.
            let mut kept: Vec<Vec<u8>> = Vec::new();
            let mut record = Vec::new();
            while bu_io::read_until(&mut input, end, &mut record).map_err(reading)? > 0 {
                population += 1;
                if kept.len() < capacity {
                    kept.push(record.clone());
                } else {
                    let slot = draw.below(population)?;
                    if slot < capacity {
                        kept[slot].clone_from(&record);
                    }
                }
                // Only the last one can be without an end.
                if record.last() != Some(&end) {
                    break;
                }
                record.clear();
            }
            if kept.len() == capacity && !repeat {
                // The original draws for the next record before it sees the end, and a
                // file of --random-source gives the same order here.
                draw.below(population + 1)?;
            }
            for record in &kept {
                lines.push(record.strip_suffix(&[end]).unwrap_or(record), end);
            }
        }
        // The reservoir is a uniform subset, but its order is not random.
        if population > lines.places.len() {
            for i in 0..lines.places.len() {
                let j = i + draw.below(lines.places.len() - i)?;
                lines.places.swap(i, j);
            }
        }
    }
    let size = range.map_or(lines.places.len(), |r| r.1);
    if let Some(path) = random_path.filter(|_| repeat || limit != Some(0)) {
        // It must be there even if one record, or a part of an empty file, needs no draw.
        if size == 1 || size == 0 && limit.is_some() && !echo && range.is_none() {
            Source(path, None).open()?;
        }
    }
    if repeat && size == 0 && limit != Some(0) {
        return Err(io::Error::other("no lines to repeat"));
    }
    let wanted = limit.unwrap_or(usize::MAX);
    if !repeat && range.is_none() && population <= size {
        // Only the places of the records move, and no more of them than are asked for.
        for i in 0..wanted.min(size) {
            let j = i + draw.below(size - i)?;
            lines.places.swap(i, j);
        }
    }
    let mut emit = Emit {
        lines,
        range,
        size,
        population,
        wanted,
        repeat: repeat && !drawn,
        end,
        draw,
    };
    if let Some(path) = output {
        let named = |e| bu_diag::labeled(bu_diag::input_name(path), e);
        let itself =
            !echo && range.is_none() && is_itself(p.operands.first().map(|name| &**name), path);
        if repeat && limit.is_none() {
            if itself {
                let e = "endless output would replace the input";
                return Err(named(io::Error::other(e)));
            }
            bu_io::buffered(File::create(path).map_err(named)?, |w| emit.run(w))?
        } else {
            // A failed draw must leave an existing output (possibly the input) intact.
            let mut data = Vec::new();
            emit.run(&mut data)?;
            match itself {
                true => replace(path, &data)?,
                false => std::fs::write(path, data).map_err(named)?,
            }
        }
    } else {
        bu_diag::stdout(|w| emit.run(w))?
    }
    Ok(0)
}
