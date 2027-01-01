//! Groups for a key exchange in which the server chooses one (-M, moduli(5)): a sieve finds numbers
//! that can be safe primes, and tests then tell which of them are.
//!
//! A safe prime p is one more than twice another prime q. Both are at 5 when they are divided by 6,
//! but for the smallest, so only such q are looked at.
use crate::{fatal, options::Options, why, Result};
use bu_cipher::{dh, fresh::is_prime, random};
use bu_ssh::log;
use bu_time::{Timestamp, Zone};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Write},
    num::NonZero,
    path::Path,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Task {
    Generate,
    Screen,
}

/// The sizes of p: those that the test of a prime takes.
const LEAST: usize = 512;
const MOST: usize = 10240;
/// The primes of the sieve are below this. A larger one costs more time here than a power does that
/// it saves.
const SMALL: usize = 1 << 30;
/// How far apart two numbers of the sieve are, and what is left of each.
const STEP: u64 = 6;
const REST: u64 = 5;
/// The types of a number, and the tests that it has had: moduli(5) has both.
const SAFE: u64 = 2;
const GERMAIN: u64 = 4;
const COMPOSITE: u64 = 1;
const SIEVED: u64 = 2;
const TESTED: u64 = 4;
/// The generators that a group can have. None of them makes only the half of the numbers, as a
/// square would.
const GENERATORS: [u8; 3] = [2, 3, 5];
/// The most numbers that are tested before what was found is written.
const BATCH: usize = 256;

/// A whole number, its lowest limb first.
#[derive(Clone, Debug, PartialEq)]
struct Number(Vec<u64>);
impl Number {
    fn hex(text: &[u8]) -> Option<Self> {
        let digit = |b: &u8| char::from(*b).to_digit(16);
        let digits = text.iter().map(digit).collect::<Option<Vec<_>>>()?;
        let limb = |part: &[u32]| part.iter().fold(0, |n, d| n << 4 | u64::from(*d));
        let own = Self(digits.rchunks(16).map(limb).collect());
        (own.bits() > 0).then_some(own)
    }
    fn read(raw: &[u8]) -> Self {
        let limb = |part: &[u8]| part.iter().fold(0, |n, b| n << 8 | u64::from(*b));
        Self(raw.rchunks(8).map(limb).collect())
    }
    /// Without zeros in front.
    fn bytes(&self) -> Vec<u8> {
        let all: Vec<u8> = self
            .0
            .iter()
            .rev()
            .flat_map(|limb| limb.to_be_bytes())
            .collect();
        let zeros = all.iter().take_while(|b| **b == 0).count();
        all[zeros..].to_vec()
    }
    fn text(&self) -> String {
        let digit = |four: u8| char::from(b"0123456789ABCDEF"[usize::from(four)]);
        let digits = self
            .bytes()
            .into_iter()
            .flat_map(|b| [digit(b >> 4), digit(b & 15)]);
        digits.skip_while(|digit| *digit == '0').collect()
    }
    fn bits(&self) -> usize {
        let top = self.0.iter().rposition(|limb| *limb > 0);
        top.map_or(0, |at| 64 * at + 64 - self.0[at].leading_zeros() as usize)
    }
    fn plus(mut self, mut more: u64) -> Self {
        for limb in &mut self.0 {
            let (sum, over) = limb.overflowing_add(more);
            *limb = sum;
            more = over.into();
        }
        if more > 0 {
            self.0.push(more);
        }
        self
    }
    /// One more than twice the number.
    fn safe(&self) -> Self {
        let mut low = 1;
        let mut own = Vec::new();
        for limb in self.0.iter().chain([&0]) {
            own.push(limb << 1 | low);
            low = limb >> 63;
        }
        Self(own)
    }
    /// The half, without what is left.
    fn half(&self) -> Self {
        let high = self.0[1..].iter().chain([&0]);
        Self(
            self.0
                .iter()
                .zip(high)
                .map(|(low, high)| low >> 1 | high << 63)
                .collect(),
        )
    }
    /// What is left after a division by a number below 2^32.
    fn rest(&self, by: u64) -> u64 {
        self.0.iter().rev().fold(0, |rest, limb| {
            let high = (rest << 32 | limb >> 32) % by;
            (high << 32 | limb & 0xffff_ffff) % by
        })
    }
}

/// A moment as the users of this computer see it, and in the form of the file, which is for all.
fn now() -> Timestamp {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timestamp::new(now.as_secs() as i64, 0).unwrap_or_else(|_| unreachable!("a time of a clock"))
}
fn stamp() -> String {
    Zone::utc()
        .format(now(), "%Y%m%d%H%M%S")
        .unwrap_or_default()
}
fn tell(text: &str) {
    let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let time = zone
        .format(now(), "%a %b %e %H:%M:%S %Y")
        .unwrap_or_default();
    log::info(&format!("{time} {text}"));
}
/// A number of an option from 1 to `most`.
fn number(text: &[u8], most: u64) -> Result<u64> {
    let what = crate::options::number(text, most);
    what.map_err(|what| {
        let text = bu_ssh::config::shown(text);
        fatal(&format!("Invalid number: {text} ({what})"))
    })
}

pub fn run(options: &Options, task: Task) -> Result<()> {
    let out = match &options.wish.files[..] {
        [] => return Err(fatal("No output file specified")),
        [out] => out,
        _ => return Err(fatal("Too many output files specified")),
    };
    match task {
        Task::Generate => generate(options, out),
        Task::Screen => screen(options, out),
    }
}

/// Write numbers that no small prime divides, and whose double and one none does either.
fn generate(options: &Options, out: &Path) -> Result<()> {
    let (mut bits, mut start, mut memory) = (options.bits.unwrap_or(2048), None, None);
    for extra in &options.extras {
        if let Some(text) = extra.strip_prefix(b"bits=") {
            bits = number(text, u32::MAX.into())? as usize;
        } else if let Some(text) = extra.strip_prefix(b"start=") {
            let own = Number::hex(text).filter(|own| own.0.len() <= 2 * MOST / 64);
            start = Some(own.ok_or_else(|| fatal("Invalid start point."))?);
        } else if let Some(text) = extra.strip_prefix(b"memory=") {
            let given = number(text, 127).ok().filter(|own| *own >= 8);
            let given = given.ok_or_else(|| fatal("Invalid memory amount (min 8, max 127)"))?;
            memory = Some(given as usize);
        } else {
            let text = bu_ssh::config::shown(extra);
            return Err(fatal(&format!(
                "Option \"{text}\" is unsupported for moduli generation"
            )));
        }
    }
    if !(LEAST..=MOST).contains(&bits) {
        let (what, than, limit) = match bits < LEAST {
            true => ("few", '<', LEAST),
            false => ("many", '>', MOST),
        };
        return Err(fatal(&format!("Too {what} bits: {bits} {than} {limit}")));
    }
    // Safe primes get rarer with the square of their length, so a longer one has more numbers.
    let count = match memory {
        Some(memory) => memory << 23,
        None => (1 << 27) / STEP as usize * bits.div_ceil(1024),
    };
    let span = count as u64 * STEP;
    let start = match start {
        Some(own) => own,
        None => {
            anywhere(bits - 1, span).map_err(|error| fatal(&format!("random: {}", why(&error))))?
        }
    };
    let start = start.clone().plus((REST + STEP - start.rest(STEP)) % STEP);
    let file = appended(out, "modulus candidate")?;
    tell(&format!("Sieve next {span} plus {}-bit", bits - 1));
    let began = Instant::now();
    let (open, primes) = sieve(&start, count);
    tell(&format!(
        "Sieved with {primes} small primes in {} seconds",
        began.elapsed().as_secs()
    ));
    let (time, mut file, mut found) = (stamp(), BufWriter::new(file), 0);
    for at in (0..count).filter(|at| open[at / 64].load(Ordering::Relaxed) >> (at % 64) & 1 == 0) {
        let own = start.clone().plus(at as u64 * STEP);
        // The size is that of the prime that it leads to, less one.
        let size = own.bits() - 1;
        found += 1;
        let line = writeln!(
            file,
            "{time} {GERMAIN} {SIEVED} {primes} {size} 0 {}",
            own.text()
        );
        line.map_err(|error| unwritten(out, &error))?;
    }
    file.flush().map_err(|error| unwritten(out, &error))?;
    tell(&format!("Found {found} candidates"));
    Ok(())
}
fn appended(path: &Path, what: &str) -> Result<File> {
    let file = File::options().append(true).create(true).open(path);
    file.map_err(|error| {
        fatal(&format!(
            "Couldn't open {what} file \"{}\": {}",
            path.display(),
            why(&error)
        ))
    })
}
fn unwritten(path: &Path, error: &io::Error) -> crate::Exit {
    fatal(&format!("write {}: {}", path.display(), why(error)))
}
/// A random number of so many bits, so that what follows it has as many.
fn anywhere(bits: usize, span: u64) -> io::Result<Number> {
    loop {
        let mut raw = Vec::new();
        while raw.len() < bits.div_ceil(8) {
            raw.extend(random::<64>()?);
        }
        raw.truncate(bits.div_ceil(8));
        let top = (bits - 1) % 8;
        raw[0] = raw[0] & ((1 << top) - 1) | 1 << top;
        let own = Number::read(&raw);
        if own.clone().plus(span + STEP).bits() == bits {
            return Ok(own);
        }
    }
}
/// Strike out what a small prime divides, or whose double and one it does. The answer has a bit for
/// each number, which is set when that is struck out, and the number of primes.
fn sieve(start: &Number, count: usize) -> (Vec<AtomicU64>, usize) {
    let many = thread::available_parallelism()
        .map_or(1, NonZero::get)
        .min(16);
    let base = primes_below(1 << (SMALL.ilog2() / 2 + 1));
    let part = SMALL.div_ceil(many).next_multiple_of(1 << 16);
    let struck: Vec<_> = (0..count.div_ceil(64)).map(|_| AtomicU64::new(0)).collect();
    let primes = thread::scope(|scope| {
        let (base, struck) = (&base, &struck);
        let run = |at: usize| {
            scope.spawn(move || {
                let mut primes = 0usize;
                each_prime(
                    base,
                    at * part,
                    ((at + 1) * part).min(SMALL),
                    &mut |prime| {
                        primes += 1;
                        strike(struck, count, start, prime);
                    },
                );
                primes
            })
        };
        let all: Vec<_> = (0..many).map(run).collect();
        let done = all.into_iter().map(|one| one.join());
        done.map(|one| one.unwrap_or_else(|_| unreachable!("a thread that only counts")))
            .sum()
    });
    (struck, primes)
}
fn strike(struck: &[AtomicU64], count: usize, start: &Number, prime: u64) {
    // The step leaves nothing that these divide.
    if STEP % prime == 0 {
        return;
    }
    let first = start.rest(prime);
    // What gives 1 with the step.
    let inverse = match prime % STEP {
        1 => prime - (prime - 1) / STEP,
        _ => (prime + 1) / STEP,
    };
    for wanted in [0, (prime - 1) / 2] {
        let mut at = ((wanted + prime - first) % prime * inverse % prime) as usize;
        while at < count {
            struck[at / 64].fetch_or(1 << (at % 64), Ordering::Relaxed);
            at += prime as usize;
        }
    }
}
fn primes_below(end: usize) -> Vec<u64> {
    let mut open = vec![true; end];
    for n in (2..end).take_while(|n| n * n < end) {
        if open[n] {
            (n * n..end).step_by(n).for_each(|at| open[at] = false);
        }
    }
    (2..end).filter(|n| open[*n]).map(|n| n as u64).collect()
}
/// Go through the primes from `from` on and below `to`, with those up to the root of `to`.
fn each_prime(base: &[u64], from: usize, to: usize, each: &mut dyn FnMut(u64)) {
    // As much as the nearest memory has room for.
    const PIECE: usize = 1 << 16;
    let mut open = vec![true; PIECE];
    for low in (from..to).step_by(PIECE) {
        let high = (low + PIECE).min(to);
        open.fill(true);
        for prime in base
            .iter()
            .map(|p| *p as usize)
            .take_while(|p| p * p < high)
        {
            let first = (prime * prime).max(low.next_multiple_of(prime));
            (first..high)
                .step_by(prime)
                .for_each(|at| open[at - low] = false);
        }
        let primes = (low.max(2)..high).filter(|at| open[at - low]);
        primes.for_each(|prime| each(prime as u64));
    }
}

/// A line of the file.
struct Line {
    /// The prime of the group, and the one that it is made from.
    whole: Number,
    half: Number,
    generator: u8,
    tests: u64,
    trials: u64,
}
/// What a line says, or none for one that is no number to test. An error is for a line that is no
/// line of the file.
fn line(text: &[u8], wanted: Option<u8>) -> std::result::Result<Option<Line>, ()> {
    let words: Vec<_> = text
        .split(|b| b" \t\r".contains(b))
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() || words[0].starts_with(b"#") {
        return Ok(None);
    }
    let [_, kind, tests, trials, size, _, digits] = words[..] else {
        return Ok(None);
    };
    let count = |text: &[u8]| {
        std::str::from_utf8(text)
            .ok()
            .and_then(|text| text.parse::<u64>().ok())
    };
    let all = (count(kind), count(tests), count(trials), count(size));
    let (Some(kind), Some(tests), Some(trials), Some(size)) = all else {
        return Ok(None);
    };
    let own = Number::hex(digits).ok_or(())?;
    let (whole, half) = match kind {
        GERMAIN => (own.safe(), own),
        _ => (own.clone(), own.half()),
    };
    // Each line has the size of its own number, less one.
    let sizes = (LEAST..=MOST).contains(&whole.bits());
    let size = match kind {
        GERMAIN => size == half.bits() as u64 - 1,
        _ => size == whole.bits() as u64 - 1,
    };
    if !sizes || !size || tests & COMPOSITE != 0 || whole.0[0] & 3 != 3 || whole.rest(3) != 2 {
        return Ok(None);
    }
    let raw = whole.bytes();
    let fits =
        |own: &u8| wanted.is_none_or(|wanted| *own == wanted) && !dh::is_square(&raw, &[*own]);
    let Some(generator) = GENERATORS.into_iter().find(fits) else {
        return Ok(None);
    };
    Ok(Some(Line {
        whole,
        half,
        generator,
        tests,
        trials,
    }))
}
/// Why a number is no safe prime. None is for one that is.
fn flaw(line: &Line, trials: u64) -> io::Result<Option<&'static str>> {
    let prime = |own: &Number| is_prime(&own.bytes()) == Some(true);
    if !prime(&line.half) {
        return Ok(Some("q failed first possible prime test"));
    }
    if !prime(&line.whole) {
        return Ok(Some("p is not prime"));
    }
    for (own, name) in [
        (&line.half, "q is not prime"),
        (&line.whole, "p is not prime"),
    ] {
        for _ in 0..trials {
            if !passes(own)? {
                return Ok(Some(name));
            }
        }
    }
    Ok(None)
}
/// The test of Miller and Rabin with a random number (FIPS 186-5 appendix B.3.1).
fn passes(own: &Number) -> io::Result<bool> {
    let modulus = own.bytes();
    let less = Number([&[own.0[0] - 1], &own.0[1..]].concat());
    let twos = less.0.iter().take_while(|limb| **limb == 0).count();
    let twos = 64 * twos as u32 + less.0[twos].trailing_zeros();
    let odd = (0..twos).fold(less.clone(), |own, _| own.half());
    let base = loop {
        let mut raw = Vec::new();
        while raw.len() < modulus.len() {
            raw.extend(random::<64>()?);
        }
        raw.truncate(modulus.len());
        raw[0] &= modulus[0];
        if dh::inside(&modulus, &raw) {
            break raw;
        }
    };
    let [mut power, one, last] = [
        dh::public_power(&modulus, &base, &odd.bytes()),
        Number(vec![1]).bytes(),
        less.bytes(),
    ];
    let is = |power: &[u8], own: &[u8]| power.iter().skip_while(|b| **b == 0).eq(own);
    if is(&power, &one) || is(&power, &last) {
        return Ok(true);
    }
    for _ in 1..twos {
        power = dh::public_power(&modulus, &power, &[2]);
        if is(&power, &last) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Write those of the numbers in a file that are safe primes.
fn screen(options: &Options, out: &Path) -> Result<()> {
    let (mut trials, mut wanted) = (100, None);
    let (mut lines, mut skip, mut mark) = (u64::MAX, 0, None);
    for extra in &options.extras {
        let more = i64::MAX as u64;
        if let Some(text) = extra.strip_prefix(b"lines=") {
            lines = number(text, more)?;
        } else if let Some(text) = extra.strip_prefix(b"start-line=") {
            skip = if text == b"0" { 0 } else { number(text, more)? };
        } else if let Some(text) = extra.strip_prefix(b"checkpoint=") {
            mark = Some(Path::new(bu_sys::os_str(text)));
        } else if let Some(text) = extra.strip_prefix(b"prime-tests=") {
            trials = number(text, i32::MAX as u64)?;
        } else if let Some(text) = extra.strip_prefix(b"generator=") {
            let own = GENERATORS
                .into_iter()
                .find(|own| own.to_string().as_bytes() == text);
            wanted = Some(own.ok_or_else(|| fatal("a generator is 2, 3, or 5"))?);
        } else {
            let text = bu_ssh::config::shown(extra);
            return Err(fatal(&format!(
                "Option \"{text}\" is unsupported for moduli screening"
            )));
        }
    }
    let input = match &options.file {
        Some(path) if path.as_os_str() != "-" => {
            let name = path.display();
            let text = fs::read(path);
            text.map_err(|error| {
                fatal(&format!(
                    "Couldn't open modulus candidate file \"{name}\": {}",
                    why(&error)
                ))
            })?
        }
        _ => {
            let mut text = Vec::new();
            let read = io::stdin().read_to_end(&mut text);
            read.map_err(|error| fatal(&format!("standard input: {}", why(&error))))?;
            text
        }
    };
    let mut file = appended(out, "moduli")?;
    let all: Vec<_> = input.split_inclusive(|b| *b == b'\n').collect();
    let done = mark.and_then(|mark| fs::read_to_string(mark).ok());
    let done = done
        .and_then(|text| text.trim().parse::<u64>().ok())
        .unwrap_or(0);
    let end = (all.len() as u64).min(skip.saturating_add(lines));
    log::debug(&format!(
        "process from line {} to line {end}",
        skip.max(done)
    ));
    let many = thread::available_parallelism()
        .map_or(1, NonZero::get)
        .clamp(1, BATCH);
    let (began, mut saved) = (Instant::now(), Instant::now());
    let (mut found, mut tried) = (0, 0);
    let rest = all
        .iter()
        .enumerate()
        .take(end as usize)
        .skip(skip.max(done) as usize);
    let mut rest = rest.peekable();
    while rest.peek().is_some() {
        let mut batch = Vec::new();
        for (at, text) in rest.by_ref().take(BATCH) {
            let own = line(text.trim_ascii_end(), wanted)
                .map_err(|()| fatal(&format!("line {} has no number of base 16", at + 1)))?;
            batch.extend(own.map(|own| (at + 1, own)));
        }
        tried += batch.len();
        // Who is done with one takes the next one, as few take long.
        let next = AtomicUsize::new(0);
        let work = || {
            let mut own = Vec::new();
            loop {
                let at = next.fetch_add(1, Ordering::Relaxed);
                let Some((_, line)) = batch.get(at) else {
                    return own;
                };
                own.push((at, flaw(line, trials)));
            }
        };
        let mut answers = thread::scope(|scope| {
            let all: Vec<_> = (1..many.min(batch.len()))
                .map(|_| scope.spawn(work))
                .collect();
            let mut own = work();
            for one in all {
                own.extend(
                    one.join()
                        .unwrap_or_else(|_| unreachable!("a thread that only counts")),
                );
            }
            own
        });
        answers.sort_by_key(|(at, _)| *at);
        let mut text = String::new();
        for ((number, line), (_, flaw)) in batch.iter().zip(answers) {
            let flaw = flaw.map_err(|error| fatal(&format!("random: {}", why(&error))))?;
            if let Some(flaw) = flaw {
                log::debug(&format!("{number:10}: {flaw}"));
                continue;
            }
            log::debug(&format!("{number:10}: p is almost certainly prime"));
            log::debug(&format!("{number:10}: q is almost certainly prime"));
            found += 1;
            // Those that it had before count too, if they were of this kind.
            let before = if line.tests & TESTED == 0 {
                0
            } else {
                line.trials
            };
            let (time, tests, trials) =
                (stamp(), line.tests | TESTED, before.saturating_add(trials));
            let (size, base) = (line.whole.bits() - 1, line.generator);
            let prime = line.whole.text();
            text += &format!("{time} {SAFE} {tests} {trials} {size} {base} {prime}\n");
        }
        file.write_all(text.as_bytes())
            .map_err(|error| unwritten(out, &error))?;
        if let Some(mark) = mark.filter(|_| saved.elapsed() > Duration::from_secs(1)) {
            let at = rest.peek().map_or(end, |(at, _)| *at as u64);
            // What the mark says to leave out is in the file for good.
            let write = |file: &mut File| writeln!(file, "{at}");
            let kept = file.sync_data();
            let kept = kept.and_then(|()| bu_sys::replace_file(mark, 0o644, write));
            kept.map_err(|error| unwritten(mark, &error))?;
            saved = Instant::now();
        }
    }
    if let Some(mark) = mark.filter(|mark| mark.exists()) {
        fs::remove_file(mark).map_err(|error| unwritten(mark, &error))?;
    }
    tell(&format!(
        "Found {found} safe primes of {tried} candidates in {} seconds",
        began.elapsed().as_secs()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a slow look at each number finds.
    fn open(start: u64, at: usize) -> bool {
        let half = start + at as u64 * STEP;
        let free = |own: u64| (2..1000).all(|n| own % n != 0 || own == n);
        free(half) && free(2 * half + 1)
    }
    #[test]
    fn the_sieve_strikes_what_a_small_number_divides() {
        let (start, count) = (600_000_005, 4096);
        let struck: Vec<_> = (0..count / 64).map(|_| AtomicU64::new(0)).collect();
        each_prime(&primes_below(40), 0, 1000, &mut |prime| {
            strike(&struck, count, &Number(vec![start]), prime);
        });
        let found = |at: &usize| struck[at / 64].load(Ordering::Relaxed) >> (at % 64) & 1 == 0;
        let all: Vec<_> = (0..count).filter(found).collect();
        assert_eq!(
            all,
            (0..count).filter(|at| open(start, *at)).collect::<Vec<_>>()
        );
        assert!(!all.is_empty());
    }
    #[test]
    fn numbers_keep_their_limbs() {
        let own = Number::hex(b"fffffffffffffffffffffffffffffffb").unwrap();
        assert_eq!(own.bits(), 128);
        assert_eq!(
            own.clone().plus(5).text(),
            "100000000000000000000000000000000"
        );
        assert_eq!(own.safe().text(), "1FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF7");
        assert_eq!(own.safe().half(), Number(vec![own.0[0], own.0[1], 0]));
        assert_eq!(own.rest(1_000_003), 3021);
    }
    /// A safe prime of 512 bits, of which 2 and 3 each make only the half of the numbers.
    const PRIME: &str = "D7CCB88AAFD130B051CEDB09C267767CC197E2DE6726ED6378C61D6E0B11B0E4\
        89044D62A7E7C52FB79A9089ED7561E03D88BE6360DCDAC9564E5AC59ED1D0B7";
    #[test]
    fn a_line_has_a_safe_prime_and_a_generator_for_it() {
        let text = format!("20260101000000 2 6 100 511 2 {PRIME}");
        let own = line(text.as_bytes(), None).unwrap().unwrap();
        assert_eq!(own.generator, 5);
        assert_eq!(flaw(&own, 2).unwrap(), None);
        assert!(line(text.as_bytes(), Some(2)).unwrap().is_none());
        // Another number is no prime, and a wrong size is no line.
        let other = text.replace("E0B11B0E4", "E0B12B0E4");
        let other = line(other.as_bytes(), None).unwrap();
        assert!(other.is_none_or(|own| flaw(&own, 2).unwrap().is_some()));
        assert!(line(text.replace(" 511 ", " 512 ").as_bytes(), None)
            .unwrap()
            .is_none());
        assert!(line(b"20260101000000 2 6 100 511 2 XYZ", None).is_err());
        assert!(line(b"# a comment", None).unwrap().is_none());
    }
}
