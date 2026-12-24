//! One deterministic mutation per case. Capture and replay share this code.
use super::{Case, Fields, Json, Suite, MAX_OUTPUT};
use std::{fs::File, io::Read, path::Path};

#[derive(Clone, Copy)]
enum Mutation {
    Flip,
    Truncate,
    Length(usize),
}

#[derive(Clone, Copy)]
pub struct Fuzz {
    random: u64,
    mutation: Mutation,
    pub(crate) count: u64,
    pub status: u8,
    /// The most work a decoder may spend on the input, in steps of its meter.
    pub steps: u64,
    pub memory: u64,
}

impl Fuzz {
    pub(super) fn parse(value: Json) -> Result<Self, String> {
        let mut fields = Fields::new(value)?;
        let mutation = match fields.required_string("mutation")?.as_str() {
            "flip" => Mutation::Flip,
            "truncate" => Mutation::Truncate,
            "length" => Mutation::Length(fields.integer("offset")?.unwrap_or(0) as usize),
            _ => return Err("unknown fuzz mutation".into()),
        };
        let mut number = |key, min, max| {
            fields
                .integer(key)?
                .filter(|n| (min..=max).contains(n))
                .ok_or_else(|| format!("fuzz {key} must be in {min}..={max}"))
        };
        let spec = Self {
            random: number("seed", 0, u64::MAX)?,
            mutation,
            count: number("count", 1, 4096)?,
            status: number("status", 1, 123)? as u8,
            steps: number("steps", 1, u64::MAX)?,
            memory: number("memory", 1, 64 * 1024 * 1024)?,
        };
        fields.finish()?;
        Ok(spec)
    }

    pub(super) fn at(mut self, index: u64) -> Self {
        // Independent counters, mixed with the SplitMix64 finalizer
        // (Steele, Lea, and Flood, OOPSLA 2014, Stafford variant 13).
        let mut x = self
            .random
            .wrapping_add((index + 1).wrapping_mul(0x9e3779b97f4a7c15));
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        self.random = x ^ (x >> 31);
        self
    }

    pub fn input(&self, path: &Path) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        File::open(path)
            .and_then(|f| f.take(MAX_OUTPUT as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("fuzz input: {e}"))?;
        self.mutate(&bytes)
    }

    pub fn mutate(&self, input: &[u8]) -> Result<Vec<u8>, String> {
        if input.is_empty() || input.len() > MAX_OUTPUT {
            return Err("fuzz needs a nonempty seed file up to 1 MiB".into());
        }
        let mut bytes = input.to_vec();
        let n = self.random as usize;
        match self.mutation {
            Mutation::Truncate => bytes.truncate(n % input.len()),
            Mutation::Flip => bytes[(n / 8) % input.len()] ^= 1 << (n % 8),
            Mutation::Length(offset) => {
                let field = bytes
                    .get_mut(offset..)
                    .and_then(|s| s.get_mut(..4))
                    .ok_or("length field outside seed file")?;
                // Force a different 32-bit length, including large declarations.
                let mask = (n as u32) | 1;
                for (byte, delta) in field.iter_mut().zip(mask.to_le_bytes()) {
                    *byte ^= delta;
                }
            }
        }
        Ok(bytes)
    }

    pub fn check(&self, status: &str) -> Result<(), String> {
        if status != self.status.to_string() {
            return Err(format!("expected fuzz exit {}, got {status}", self.status));
        }
        Ok(())
    }
}

/// A reader for tests that panics when it is read more than the given times, as
/// by a decoder that does not notice the end of its input.
pub struct Rationed<R>(pub R, pub u64);

impl<R: Read> Read for Rationed<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.1 = self.1.checked_sub(1).expect("read too many times");
        self.0.read(buf)
    }
}

/// The damaged inputs of a suite, each with its case. A decoder's own tests run
/// them with `Fuzz::steps` as the most work that one may take.
pub fn damaged(suite: impl AsRef<Path>) -> Result<Vec<(Case, Vec<u8>)>, String> {
    let suite = suite.as_ref();
    let manifest = suite.join("manifest.json");
    let text = std::fs::read_to_string(&manifest).map_err(|e| format!("{manifest:?}: {e}"))?;
    let mut inputs = Vec::new();
    for case in Suite::parse(&text)?.cases {
        if let Some(fuzz) = &case.fuzz {
            let name = format!("inputs/{}.in", case.input_id());
            let bytes = fuzz.input(&suite.join(name))?;
            inputs.push((case, bytes));
        }
    }
    if inputs.is_empty() {
        return Err(format!("{manifest:?} has no damaged inputs"));
    }
    Ok(inputs)
}
