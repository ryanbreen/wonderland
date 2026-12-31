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
    identify(
        &input,
        Tests {
            all: true,
            ..Tests::default()
        },
        &limits,
    );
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
                    file.iter_mut()
                        .skip(at)
                        .take(wide)
                        .for_each(|byte| *byte = value);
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

/// What a file with these bytes at its start is, and how often bytes behind them were read. All
/// that follows is zeros.
fn blank(head: &[u8], size: u64) -> (String, u32) {
    let reads = std::cell::Cell::new(0);
    let read = |_: u64, buffer: &mut [u8]| {
        reads.set(reads.get() + 1);
        buffer.fill(0);
        Ok(())
    };
    let input = Input {
        head,
        size: Some(size),
        read_at: Some(&read),
        executable: false,
    };
    let report = identify(&input, Tests::default(), &Limits::default());
    let words = String::from_utf8_lossy(&report.matches[0].description).into_owned();
    (words, reads.get())
}

#[test]
fn an_empty_disk_image_is_data() {
    for size in [2, 1000, 32_034, 32_066, 901_120, 20 << 30] {
        let head = vec![0; (size as usize).min(Limits::default().bytes)];
        let (words, reads) = blank(&head, size);
        assert_eq!(words, "data", "{size}");
        assert!(reads < 10, "{size}: {reads} reads");
    }
}

#[test]
fn a_tape_ends_with_the_head() {
    let record = [&80u32.to_le_bytes()[..], &[b'Q'; 80], &80u32.to_le_bytes()].concat();
    let tape = [&[0; 8][..], &record.repeat(3), &record[..40]].concat();
    assert_eq!(blank(&tape, 1 << 40), ("SIMH tape data".into(), 0));
    assert_eq!(blank(&record[..40], 40).0, "data");
}

#[test]
fn a_text_is_not_what_its_first_letters_are_elsewhere() {
    let before = "x".repeat(256);
    for start in [
        "HAVE A NICE DAY",
        "HAPPY DAYS",
        "C64 tapes",
        "PACKAGE @name",
        "WordPro",
        "BLENDER",
        "BZ3v1",
        "FLIF",
        "IWAD",
        "PP20",
        "DOS",
        "SEQ",
        "gcno",
        "regf",
        "notes a sdbf",
        &format!("{before}SEGA Games"),
    ] {
        let text = format!("{start} are what this is about, and it goes on. {before}\n");
        let (words, _) = blank(text.as_bytes(), text.len() as u64);
        assert!(words.starts_with("ASCII text"), "{start:?}: {words}");
    }
    let smile = ":)\npeople like this\n";
    assert_eq!(blank(smile.as_bytes(), smile.len() as u64).0, "ASCII text");
}
