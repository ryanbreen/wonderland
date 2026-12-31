//! Files that are damaged at random have to get an answer, and in a short time.
use bu_case::Fixture;
use bu_magic::{identify, Input, Limits, Tests};
use std::{fs, io::Read, path::Path, time::Instant};

/// A generator of Marsaglia's, "Xorshift RNGs", section 3.
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % end.max(1) as u64) as usize
    }
}

fn ask(file: &[u8]) {
    let read = |at: u64, into: &mut [u8]| {
        let start = usize::try_from(at).unwrap_or(usize::MAX).min(file.len());
        (&file[start..]).read_exact(into)
    };
    let limits = Limits::default();
    let input = Input {
        head: &file[..file.len().min(limits.bytes)],
        size: Some(file.len() as u64),
        read_at: Some(&read),
        executable: false,
    };
    identify(&input, Tests { all: true, ..Tests::default() }, &limits);
}

#[test]
fn damaged_files_get_an_answer() {
    let suite = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../file/suite/fixtures");
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for name in ["old-formats", "own-old-formats"] {
        let text = fs::read_to_string(suite.join(format!("{name}.json"))).unwrap();
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("damaged-{name}"));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        Fixture::parse(&text).unwrap().materialize(&folder).unwrap();
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            let whole = fs::read(&path).unwrap();
            let started = Instant::now();
            for round in 0..100 {
                let mut file = whole.clone();
                // Most of what is read is near the start, so most of the damage is too.
                for _ in 0..1 + round % 12 {
                    let near = if random.below(4) > 0 { 160 } else { file.len() };
                    let at = random.below(near.min(file.len()));
                    let wide = 1 + random.below(4);
                    let value = [0, 0xff, 0x7f, 0x80, random.below(256) as u8][random.below(5)];
                    file.iter_mut().skip(at).take(wide).for_each(|byte| *byte = value);
                }
                if round % 5 == 0 {
                    file.truncate(random.below(file.len()));
                }
                ask(&file);
            }
            let spent = started.elapsed().as_secs();
            assert!(spent < 60, "{} took {spent} seconds", path.display());
        }
        fs::remove_dir_all(&folder).unwrap();
    }
}
