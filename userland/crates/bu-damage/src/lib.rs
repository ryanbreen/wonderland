//! Damaged forms of good input, for tests that call the parsers of what a server sends.
//!
//! A test records good input, and [`run`] gives the parser one changed copy after the other. It
//! fails when the parser panics, does not end, or takes more memory than the test allows. The
//! changes come from a fixed seed, so a run always tries the same ones. By hand,
//! `DAMAGE="SEED SECONDS" cargo test --release -p CRATE damaged -- --nocapture` tries others for
//! that long, and says how many.
#![forbid(unsafe_code)]
use bu_sys::measure;
use std::{
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

/// This counts the memory of each test that uses this crate.
#[global_allocator]
static MEMORY: measure::Measured = measure::Measured;

/// Numbers that look random, but are the same for the same seed (SplitMix64: Steele, Lea, and
/// Flood, OOPSLA 2014).
#[derive(Clone)]
pub struct Random(pub u64);
impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let x = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let x = (x ^ x >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ x >> 31
    }
    /// A number below this one, or 0.
    pub fn below(&mut self, end: usize) -> usize {
        (self.next() >> 1) as usize % end.max(1)
    }
}

/// Bytes that end something, or begin it, in one format or another.
const SIGNS: &[u8] = b"\0\x01\x7f\x80\xff\r\n\t \"'(){}[]<>*,;:=%/\\-+.0123456789";
/// Texts for numbers that are too large, too small, or no numbers.
const NUMBERS: &[&[u8]] = &[
    b"0",
    b"-1",
    b"255",
    b"65536",
    b"2147483648",
    b"4294967295",
    b"18446744073709551615",
    b"99999999999999999999999",
    b"ffffffffffffffff",
];

/// A changed copy of one of the good inputs.
pub fn changed(good: &[Vec<u8>], random: &mut Random) -> Vec<u8> {
    let mut bytes = good[random.below(good.len())].clone();
    for _ in 0..1 + random.below(4) {
        let at = random.below(bytes.len());
        let some = 1 + random.below(16);
        let end = bytes.len().min(at + some);
        match random.below(10) {
            0 | 1 if at < bytes.len() => bytes[at] ^= 1 << random.below(8),
            2 if at < bytes.len() => bytes[at] = random.next() as u8,
            3 if at < bytes.len() => bytes[at] = SIGNS[random.below(SIGNS.len())],
            // A length, with any of the usual sizes.
            4 => {
                let size = [1, 2, 3, 4, 8][random.below(5)];
                let number = match random.below(4) {
                    0 => u64::MAX,
                    1 => 0,
                    2 => u64::MAX >> 1 + random.below(63),
                    _ => random.below(300) as u64,
                };
                let digits = &number.to_be_bytes()[8 - size..];
                let end = bytes.len().min(at + size);
                bytes[at..end].copy_from_slice(&digits[..end - at]);
            }
            5 => drop(bytes.drain(at..end)),
            6 => {
                let part = bytes[at..end].to_vec();
                let to = random.below(bytes.len() + 1);
                let times = [1, 1, 2, 300][random.below(4)];
                bytes.splice(to..to, part.repeat(times));
            }
            7 => {
                let number = NUMBERS[random.below(NUMBERS.len())];
                // It takes the place of the digits that are there.
                let digits = bytes[at..].iter().take_while(|b| b.is_ascii_hexdigit());
                let end = at + digits.count();
                bytes.splice(at..end, number.iter().copied());
            }
            8 => {
                let other = &good[random.below(good.len())];
                let from = random.below(other.len());
                bytes.truncate(at);
                bytes.extend(&other[from..]);
            }
            9 => bytes.truncate(at),
            _ => {}
        }
    }
    bytes
}

/// Says which input it was, when the test fails.
struct Told<'a>(&'a str, u64, u64, &'a [u8]);
impl Drop for Told<'_> {
    fn drop(&mut self) {
        if thread::panicking() {
            let Self(name, seed, number, bytes) = self;
            bu_sys::eprintln!(
                "{name}: input {number} of seed {seed}: {}",
                bytes.escape_ascii()
            );
        }
    }
}

/// Call a parser with this many damaged inputs. Each may take this many bytes of memory at once,
/// and some more for each of its own, and a few seconds.
pub fn run(name: &str, count: u64, memory: usize, good: &[Vec<u8>], mut parse: impl FnMut(&[u8])) {
    let own = std::env::var("DAMAGE").unwrap_or_default();
    let mut own = own.split(' ').filter_map(|word| word.parse::<u64>().ok());
    let (seed, time) = (own.next().unwrap_or(1), own.next());
    // The good ones are good.
    good.iter().for_each(|bytes| parse(bytes));
    let start = Instant::now();
    let done = Arc::new(AtomicU64::new(0));
    let (seen, title) = (Arc::downgrade(&done), name.to_string());
    thread::spawn(move || {
        let mut last = None;
        while let Some(now) = seen.upgrade().map(|done| done.load(Relaxed)) {
            if last.replace(now) == Some(now) {
                bu_sys::eprintln!("{title}: input {now} of seed {seed} does not end");
                std::process::abort();
            }
            thread::sleep(Duration::from_secs(20));
        }
    });
    let mut number = 0;
    let mut most = 0;
    loop {
        let more = match time {
            Some(time) => start.elapsed() < Duration::from_secs(time),
            None => number < count,
        };
        if !more {
            break;
        }
        // Each input depends on its number alone, so that it can come again by itself.
        let mut random = Random(seed.rotate_left(40) ^ number);
        let bytes = changed(good, &mut random);
        let told = Told(name, seed, number, &bytes);
        measure::reset();
        parse(&bytes);
        let took = measure::most();
        let limit = memory + 128 * bytes.len();
        assert!(took <= limit, "{took} bytes of memory for {}", bytes.len());
        most = most.max(took);
        drop(told);
        number += 1;
        done.store(number, Relaxed);
    }
    let time = start.elapsed().as_secs_f32();
    bu_sys::println!(
        "{name}: {number} inputs of seed {seed} in {time:.1} s, and at most {most} bytes of memory"
    );
}

#[test]
fn what_a_parser_must_not_do() {
    let good = [b"12 34\r\n".to_vec(), vec![0; 40]];
    let fails = |memory, parse: fn(&[u8])| {
        thread::spawn(move || run("a test", 2000, memory, &[b"12 34\r\n".to_vec()], parse))
            .join()
            .is_err()
    };
    assert!(!fails(100, |_| {}));
    assert!(fails(100, |bytes| assert!(!bytes.is_empty())));
    assert!(fails(1000, |bytes| drop(vec![0; 200 * bytes.len()])));
    // The same seed makes the same inputs, and most of them are new.
    let all = |seed| -> Vec<_> {
        let mut random = Random(seed);
        (0..1000).map(|_| changed(&good, &mut random)).collect()
    };
    assert!(all(1) == all(1) && all(1) != all(2));
    let same = all(1).iter().filter(|bytes| good.contains(bytes)).count();
    assert!(same < 100, "{same}");
}
