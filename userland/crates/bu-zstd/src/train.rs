//! Train a dictionary from samples: RFC 8878 section 5 for the format, and
//! "Effective Construction of Relative Lempel-Ziv Dictionaries" (Liao, Petri,
//! Moffat, and Wirth, 2016) for the choice of the content.
//!
//! The samples are cut into epochs. Each epoch gives its best segment of k
//! bytes: the one whose strings of d bytes occur in the most samples. A string
//! that was chosen once counts for nothing after that.
use super::*;
use crate::{
    matcher::{Matcher, Part, PAD},
    params::Params,
    write::{tables, Packer},
};

/// How to choose the content.
#[derive(Clone, Debug)]
pub struct Training {
    /// The largest dictionary, with its tables.
    pub size: usize,
    /// None derives an ID from the content.
    pub id: Option<u32>,
    pub level: i32,
    /// The length of a segment, or none to try `steps` lengths.
    pub k: Option<usize>,
    /// The length of the strings that are counted, or none to try 6 and 8.
    pub d: Option<usize>,
    pub steps: usize,
    /// The share of the samples to train on, in percent. The rest judge the
    /// result. With 100, or with both k and d, all of them do both.
    pub split: usize,
    /// Accept a smaller dictionary that is at most this many percent worse.
    pub shrink: Option<usize>,
    /// The log of the size of the table of strings.
    pub table: u32,
    /// Look at one position in this many when counting.
    pub stride: usize,
    /// Leave out strings that fewer than one sample in 2^n has.
    pub rare: Option<u32>,
}
impl Default for Training {
    fn default() -> Self {
        Self {
            size: 112_640,
            id: None,
            level: 3,
            k: None,
            d: Some(8),
            steps: 4,
            split: 75,
            shrink: None,
            table: 20,
            stride: 1,
            rare: None,
        }
    }
}

/// A finished dictionary, and the k and d that it was made with.
pub struct Trained {
    pub data: Vec<u8>,
    pub k: usize,
    pub d: usize,
}

pub const SMALLEST: usize = 256;
const SEGMENTS: std::ops::RangeInclusive<usize> = 50..=2000;
/// More samples than this judge no better.
const JUDGES: usize = 1024;
const MIX: u64 = 0x9e37_79b9_7f4a_7c15;

/// The samples in one piece, and how many of them have each string.
struct Strings<'a> {
    text: Vec<u8>,
    samples: &'a [&'a [u8]],
    d: usize,
    log: u32,
    /// The samples that have the string, less one: a string that a single
    /// sample has saves nothing elsewhere.
    worth: Vec<u32>,
}
impl<'a> Strings<'a> {
    fn new(samples: &'a [&'a [u8]], d: usize, t: &Training) -> Self {
        let text = samples.concat();
        let log = t.table.min(crate::params::bits_for(text.len() as u64) + 3);
        let mut s = Self {
            text,
            samples,
            d,
            log,
            worth: vec![0; 1 << log],
        };
        let mut seen = vec![0u32; 1 << log];
        let mut start = 0;
        for (i, sample) in s.samples.iter().enumerate() {
            let end = start + sample.len();
            for at in (start..(end + 1).saturating_sub(d)).step_by(t.stride) {
                let slot = s.slot(at);
                if seen[slot] != i as u32 + 1 {
                    seen[slot] = i as u32 + 1;
                    s.worth[slot] += 1;
                }
            }
            start = end;
        }
        let least = t.rare.map_or(0, |n| s.samples.len() >> n.min(63)).max(2) as u32;
        for n in &mut s.worth {
            *n = if *n < least { 0 } else { *n - 1 };
        }
        s
    }
    fn slot(&self, at: usize) -> usize {
        let hash = self.text[at..at + self.d].iter().fold(0u64, |n, &b| {
            (n.rotate_left(5) ^ u64::from(b)).wrapping_mul(MIX)
        });
        (hash >> (64 - self.log)) as usize
    }
    /// Choose up to `size` bytes of content. The best comes last, where the
    /// distance to it is smallest.
    fn choose(&self, size: usize, k: usize) -> Vec<u8> {
        let mut parts: Vec<&[u8]> = Vec::new();
        let last = (self.text.len() + 1).saturating_sub(self.d);
        let width = k + 1 - self.d;
        let slots: Vec<u32> = (0..last).map(|at| self.slot(at) as u32).collect();
        let mut worth = self.worth.clone();
        let mut active = vec![0u16; worth.len()];
        let epochs = (size / k / 4).min(last / (10 * k)).max(1);
        let span = last.div_ceil(epochs).max(1);
        let (mut left, mut idle) = (size, 0);
        for epoch in (0..epochs).cycle() {
            if left < self.d || idle == epochs {
                break;
            }
            let range = (epoch * span).min(last)..((epoch + 1) * span).min(last);
            let (mut score, mut best) = (0u64, (0u64, 0));
            for at in range.clone() {
                let slot = slots[at] as usize;
                if active[slot] == 0 {
                    score += u64::from(worth[slot]);
                }
                active[slot] += 1;
                if at >= range.start + width {
                    let old = slots[at - width] as usize;
                    active[old] -= 1;
                    if active[old] == 0 {
                        score -= u64::from(worth[old]);
                    }
                }
                if score > best.0 {
                    best = (score, at);
                }
            }
            let end = range.end;
            for &slot in &slots[end.saturating_sub(width).max(range.start)..end] {
                active[slot as usize] = 0;
            }
            if best.0 == 0 {
                idle += 1;
                continue;
            }
            idle = 0;
            let first = (best.1 + 1).saturating_sub(width).max(range.start);
            let useful = |at: &usize| worth[slots[*at] as usize] != 0;
            let from = (first..=best.1).find(useful).unwrap_or(first);
            let to = (from..=best.1).rev().find(useful).unwrap_or(best.1);
            for &slot in &slots[from..=to] {
                worth[slot as usize] = 0;
            }
            let n = (to - from + self.d).min(left);
            parts.push(&self.text[from..from + n]);
            left -= n;
        }
        parts.reverse();
        parts.concat()
    }
}

/// A matcher that knows `content`, for these samples.
fn primed(content: &[u8], samples: &[&[u8]], level: i32) -> Matcher {
    let size = content.len() + average(samples);
    let params = Params::new(level, Some(size as u64));
    let mut m = Matcher::new(params, None);
    let data = [content, &[0; PAD]].concat();
    m.prime(Part {
        data: &data,
        base: 1,
        low: 0,
        start: content.len(),
        end: content.len(),
        reach: usize::MAX,
    });
    m
}

fn average(samples: &[&[u8]]) -> usize {
    samples.iter().map(|s| s.len()).sum::<usize>() / samples.len().max(1)
}

/// Not more than `JUDGES` of the samples, from all over.
fn some<'a>(samples: &[&'a [u8]]) -> Vec<&'a [u8]> {
    let step = samples.len().div_ceil(JUDGES).max(1);
    samples.iter().step_by(step).copied().collect()
}

/// The size of the samples when each is compressed with the dictionary.
fn cost(data: &[u8], samples: &[&[u8]], level: i32) -> Result<usize> {
    let dictionary = Dictionary::new(data.to_vec())?;
    let mut m = primed(&dictionary.content, samples, level);
    let (mut packer, mut packed, mut total) = (Packer::new(), Vec::new(), 0);
    for sample in samples {
        packer.reset();
        m.sample(&dictionary.content, sample, |found, size| {
            packed.clear();
            let smaller = packer.pack(found, size, 1, false, &mut packed);
            total += if smaller { packed.len() - 3 } else { size };
        });
    }
    Ok(total)
}

/// Put the tables for the samples and an ID before the content.
fn finish(content: &[u8], samples: &[&[u8]], t: &Training) -> Vec<u8> {
    // The offsets of a dictionary, up to 8, must lie in its content.
    let content = &[&[0; 8][content.len().min(8)..], content].concat();
    let samples = &some(samples);
    let mut m = primed(content, samples, t.level);
    let (mut literals, mut codes) = ([0; 256], [vec![0; 31], vec![0; 53], vec![0; 36]]);
    for sample in samples {
        m.sample(content, sample, |found, _| {
            for &b in found.literals() {
                literals[usize::from(b)] += 1;
            }
            for s in &found.list {
                codes[0][s.offset.ilog2() as usize] += 1;
                codes[1][usize::from(write::len_code(s.len))] += 1;
                codes[2][usize::from(write::run_code(s.run))] += 1;
            }
        });
    }
    let mut hash = Hash::new();
    hash.add(content);
    // RFC 8878 section 5: lower and higher ones are reserved.
    let own = 32768 + hash.finish() % ((1 << 31) - 32768);
    let mut out = dict::DICTIONARY.to_le_bytes().to_vec();
    out.extend(t.id.filter(|&id| id != 0).unwrap_or(own).to_le_bytes());
    let head = tables(&literals, &codes);
    let room = t.size.saturating_sub(8 + head.len() + 12);
    // Even tables take the least space, for a very small dictionary.
    let (head, room) = if room < 64 {
        let head = tables(&[0; 256], &[vec![0; 31], vec![0; 53], vec![0; 36]]);
        let room = t.size.saturating_sub(8 + head.len() + 12);
        (head, room)
    } else {
        (head, room)
    };
    out.extend(head);
    for offset in [1u32, 4, 8] {
        out.extend(offset.to_le_bytes());
    }
    out.extend(&content[content.len().saturating_sub(room)..]);
    out
}

/// The samples to train on, `split` percent of them from all over, and the rest.
fn parted<'a>(samples: &[&'a [u8]], split: usize) -> [Vec<&'a [u8]>; 2] {
    let (mut learn, mut judge) = (Vec::new(), Vec::new());
    for (i, sample) in samples.iter().enumerate() {
        if (i + 1) * split / 100 > i * split / 100 {
            learn.push(*sample);
        } else {
            judge.push(*sample);
        }
    }
    // A small share of a few samples can come to none.
    if learn.is_empty() {
        learn.extend(judge.pop());
    }
    [learn, judge]
}

impl Training {
    /// The samples to train on, and those to judge the results by.
    fn parts<'a>(&self, samples: &[&'a [u8]]) -> [Vec<&'a [u8]>; 2] {
        // As with the reference, one choice of k and d needs no judges.
        let split = match (self.k, self.d) {
            (Some(_), Some(_)) => 100,
            _ => self.split.min(100),
        };
        parted(samples, split)
    }
}

/// How many bytes of the samples a dictionary is made from.
pub fn learned(samples: &[&[u8]], t: &Training) -> usize {
    t.parts(samples)[0].iter().map(|s| s.len()).sum()
}

/// Train a dictionary. None means that the settings leave nothing to try.
pub fn train(samples: &[&[u8]], t: &Training) -> Result<Option<Trained>> {
    let [learn, judge] = t.parts(samples);
    let judge = some(if judge.is_empty() { samples } else { &judge });
    let lengths = match t.k {
        Some(k) => vec![k],
        None => {
            let step = ((SEGMENTS.end() - SEGMENTS.start()) / t.steps.max(1)).max(1);
            SEGMENTS.step_by(step).collect()
        }
    };
    let widths = t.d.map_or(vec![6, 8], |d| vec![d]);
    let mut best: Option<(usize, Trained)> = None;
    for &d in &widths {
        let strings = Strings::new(&learn, d, t);
        for &k in lengths.iter().filter(|&&k| k >= d && k <= t.size) {
            let content = strings.choose(t.size, k);
            let data = finish(&content, &learn, t);
            let only = t.shrink.is_none() && lengths.len() * widths.len() == 1;
            let cost = if only {
                0
            } else {
                cost(&data, &judge, t.level)?
            };
            if best.as_ref().is_none_or(|b| cost < b.0) {
                best = Some((cost, Trained { data, k, d }));
            }
        }
    }
    if let (Some((least, full)), Some(percent)) = (&best, t.shrink) {
        let strings = Strings::new(&learn, full.d, t);
        let mut size = SMALLEST;
        while size < full.data.len() {
            let (k, d) = (full.k.min(size), full.d);
            let t = Training { size, ..t.clone() };
            let data = finish(&strings.choose(size, k), &learn, &t);
            let cost = cost(&data, &judge, t.level)?;
            if cost * 100 <= least * (100 + percent) {
                return Ok(Some(Trained { data, k, d }));
            }
            size *= 2;
        }
    }
    Ok(best.map(|b| b.1))
}

#[test]
fn the_split_is_the_share_that_was_asked_for() {
    let samples = [&b"sample"[..]; 300];
    for (split, learn) in [
        (1, 3),
        (33, 99),
        (50, 150),
        (60, 180),
        (75, 225),
        (99, 297),
        (100, 300),
    ] {
        let sizes = parted(&samples, split).map(|part| part.len());
        assert_eq!(sizes, [learn, 300 - learn], "{split}");
    }
    assert_eq!(parted(&samples[..5], 10).map(|part| part.len()), [1, 4]);
}
