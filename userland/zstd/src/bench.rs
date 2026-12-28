//! -b: time levels in memory. The layouts were captured from zstd 1.5.7.
use crate::options::{refuse, Bench, Mode, Options, Refusal};
use bu_zstd::{decode_with, encode_with, list, Dictionary, Limits, MAX_LEVEL};
use std::{
    ffi::OsString,
    fs, io,
    io::Write,
    os::unix::ffi::OsStrExt,
    time::{Duration, Instant},
};

/// Bytes of synthetic text to time without an input.
const TEXT: usize = 10_000_000;

/// Words in a random order, where a few are much more common than the rest.
fn text() -> Vec<u8> {
    const PARTS: [&str; 12] = [
        "al", "ber", "co", "din", "el", "for", "ga", "hon", "is", "ko", "lu", "men",
    ];
    let mut out = Vec::with_capacity(TEXT + 16);
    let mut n = 1u64;
    while out.len() < TEXT {
        n = n.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
        let word = (n >> 33) as usize % (1 << ((n >> 60) + 1));
        for i in 0..=word % 3 {
            out.extend(PARTS[(word / 3 + i * 5) % (12 - i)].bytes());
        }
        out.push(b' ');
    }
    out.truncate(TEXT);
    out
}

/// Repeat `work` for at least `least`, and return the time of the fastest run.
fn timed(least: Duration, mut work: impl FnMut() -> io::Result<()>) -> io::Result<f64> {
    let start = Instant::now();
    let mut best = Duration::MAX;
    loop {
        let from = Instant::now();
        work()?;
        best = best.min(from.elapsed());
        if start.elapsed() >= least {
            return Ok(best.as_secs_f64().max(1e-9));
        }
    }
}

struct Input {
    name: Vec<u8>,
    data: Vec<u8>,
    /// The lengths of the files in `data`.
    files: Vec<usize>,
}

pub fn run(version: &str, o: &mut Options, b: Bench, dict: Option<&Dictionary>) -> Outcome {
    let mut inputs = Vec::new();
    if o.files == ["-"] {
        let data = text();
        inputs.push(Input {
            name: b"synthetic text".to_vec(),
            files: vec![data.len()],
            data,
        });
    } else {
        for file in o.files.iter().filter(|f| is_file(f)) {
            let data = fs::read(file).map_err(|e| unread(file, &e))?;
            inputs.push(Input {
                name: file.as_bytes().to_vec(),
                files: vec![data.len()],
                data,
            });
        }
    }
    if !b.separate && inputs.len() > 1 {
        inputs = vec![Input {
            name: format!(" {} files", inputs.len()).into_bytes(),
            files: inputs.iter().map(|i| i.data.len()).collect(),
            data: inputs.into_iter().flat_map(|i| i.data).collect(),
        }];
    }
    inputs.retain(|i| !i.data.is_empty());
    if inputs.is_empty() {
        return Err(refuse(15, "Error loading files"));
    }
    // Each result is for one level, which --adapt would change.
    o.adapt = None;
    let first = o.level;
    for input in &inputs {
        o.level = first;
        measure(version, o, b, dict, input)?;
    }
    Ok(0)
}
type Outcome = Result<u8, Refusal>;
fn is_file(file: &OsString) -> bool {
    fs::metadata(file).is_ok_and(|m| m.is_file())
}
fn unread(file: &OsString, e: &io::Error) -> Refusal {
    let reason = format!(": {}\n", bu_diag::file_error(e));
    refuse(15, [b"zstd: ", file.as_bytes(), reason.as_bytes()].concat())
}

fn measure(
    version: &str,
    o: &mut Options,
    b: Bench,
    dict: Option<&Dictionary>,
    input: &Input,
) -> Result<(), Refusal> {
    let restore = o.mode == Mode::Decompress;
    let least = Duration::from_secs(b.seconds);
    let failed = |e: io::Error| refuse(1, format!("zstd: {}\n", bu_diag::file_error(&e)));
    if o.display == 1 {
        let (n, block) = (input.data.len(), o.job >> 10);
        let line = format!(
            "bench {version} : input {n} bytes, {} seconds, {block} KB blocks\n",
            b.seconds
        );
        print(line.as_bytes())?;
    }
    let mut pieces: Vec<&[u8]> = Vec::new();
    let mut rest = &input.data[..];
    for &n in &input.files {
        let (file, after) = rest.split_at(n);
        rest = after;
        pieces.extend(file.chunks(if o.job == 0 || restore {
            n.max(1)
        } else {
            o.job
        }));
    }
    let limits = Limits {
        window: o.window_limit(),
        dictionary: dict,
        check: o.check,
        ..Limits::default()
    };
    let mut plain = input.data.len() as u64;
    let unknown = match o.display {
        ..=0 => "",
        _ => "Error 32 : Error while trying to assess decompressed size: data may be invalid \n",
    };
    if restore {
        let size = |piece: &&[u8]| {
            let frames = list(&mut io::Cursor::new(piece)).ok()?;
            frames.fault.map_or(frames.size, |_| None)
        };
        plain = pieces
            .iter()
            .map(size)
            .sum::<Option<u64>>()
            .ok_or_else(|| refuse(1, unknown))?;
        o.level = 0;
    }
    let last = if restore {
        0
    } else {
        b.end.min(MAX_LEVEL).max(o.level)
    };
    for level in o.level..=last {
        o.level = level;
        let mut packed: Vec<Vec<u8>> = pieces.iter().map(|p| p.to_vec()).collect();
        let mut speed = [0.0, 0.0];
        let rate = |time: f64| plain as f64 / time / 1e6;
        if !restore {
            let time = timed(least, || {
                for (piece, out) in pieces.iter().zip(&mut packed) {
                    out.clear();
                    let (mut s, _) = o.settings(Some(piece.len() as u64), dict);
                    s.checksum = false;
                    encode_with(*piece, out, &s)?;
                }
                Ok(())
            });
            speed[0] = rate(time.map_err(failed)?);
        }
        let mut back = Vec::with_capacity(plain as usize);
        let time = timed(least, || {
            back.clear();
            packed
                .iter()
                .try_for_each(|p| decode_with(&p[..], &mut back, &limits).map(|_| ()))
        });
        speed[1] = rate(time.map_err(failed)?);
        if !restore && back != input.data {
            return Err(refuse(1, "zstd: the restored data differ from the input\n"));
        }
        let size: usize = packed.iter().map(Vec::len).sum();
        let ratio = plain as f64 / size as f64;
        let mut name = input.name.clone();
        let [fast, faster] = speed;
        if o.display == 1 {
            let head =
                format!("-{level:<3}{size:11} ({ratio:5.3}) {fast:6.2} MB/s {faster:6.1} MB/s  ");
            print(&[head.as_bytes(), &name, b"\n"].concat())?;
        } else if o.display >= 2 {
            let digits = if fast < 10.0 { 2 } else { 1 };
            let tail = format!(
                " :{plain:10} ->{size:10} (x{ratio:5.3}), {fast:6.digits$} MB/s, {faster:6.1} MB/s\n"
            );
            name.resize(18, b' ');
            print(&[format!("{level:2}#").as_bytes(), &name, tail.as_bytes()].concat())?;
        }
    }
    Ok(())
}

fn print(text: &[u8]) -> Result<(), Refusal> {
    let mut out = io::stdout().lock();
    out.write_all(text)
        .and_then(|()| out.flush())
        .map_err(|e| refuse(1, format!("zstd: {}\n", bu_diag::file_error(&e))))
}
