use super::*;
use bu_crc::crc32;

/// The sums of sections 7.1 and 8, and of appendix B, for which a transform is its
/// prefix, a zero, its number, its suffix, and a zero.
#[test]
fn sums_of_the_constants() {
    assert_eq!(crc32(0, WORDS), 0x5136_cb04);
    let sums = [&LUT0, &LUT1, &LUT2].map(|table| crc32(0, table));
    assert_eq!(sums, [0x8e91_efb7, 0xd01a_32f4, 0x0dd7_a0d6]);
    let mut text = Vec::new();
    for (before, change, after) in TRANSFORMS {
        let number = match change {
            Change::Whole => 0,
            Change::First => 1,
            Change::All => 2,
            Change::Front(n) => 2 + n,
            Change::Back(n) => 11 + n,
        };
        text.extend([before, &[0, number], after, &[0]].concat());
    }
    assert_eq!((text.len(), crc32(0, &text)), (648, 0x3d96_5f81));
}
#[test]
fn words_of_the_dictionary() {
    // Appendix A starts with these, and with the letters of section 8 in them.
    assert_eq!(word(4, 0).unwrap(), b"time");
    assert_eq!(word(4, 1 | 5 << 10).unwrap(), b"down the ");
    assert_eq!(word(4, 2 | 58 << 10).unwrap(), b"Life, ");
    assert_eq!(word(4, 3 | 44 << 10).unwrap(), b"LEFT");
    assert_eq!(word(4, 3 | 54 << 10).unwrap(), b"");
    assert_eq!(word(4, 3 | 12 << 10).unwrap(), b"lef");
    assert!(word(4, 121 << 10).is_none() && word(3, 0).is_none() && word(25, 0).is_none());
    let mut text = "\u{e9}\u{8a9e}".as_bytes().to_vec();
    let size = ferment(&mut text);
    ferment(&mut text[size..]);
    assert_eq!(text, "\u{c9}\u{8a9b}".as_bytes());
}

/// A page, and then numbers, which need other codes.
fn sample() -> Vec<u8> {
    let mut out = Vec::new();
    let mut state = 1u32;
    for i in 0..200 {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        let size = 4 + (state >> 16) as usize % 12;
        let word = word(size, (state >> 20) as usize % 64).unwrap();
        let word = String::from_utf8_lossy(&word).into_owned();
        let row = format!(
            "<li><a href=\"/item/{i}\">The {word} of {}</a></li>\n",
            state >> 24
        );
        out.extend(row.bytes());
    }
    for i in 0..1200u32 {
        out.extend(((i * i) >> 5).to_be_bytes());
    }
    out
}
/// Gives a few bytes at a time.
struct Pieces<'a>(&'a [u8]);
impl Read for Pieces<'_> {
    fn read(&mut self, out: &mut [u8]) -> Result<usize> {
        let n = out.len().min(self.0.len()).min(1 + self.0.len() % 7);
        self.0.read(&mut out[..n])
    }
}
/// The files are what brotli(1) made of the sample, with -q 11 -w 16, and with
/// -q 5 -w 10.
#[test]
fn streams_of_the_original() {
    let streams = [
        &include_bytes!("../tests/data/best.br")[..],
        include_bytes!("../tests/data/small-window.br"),
    ];
    let sample = sample();
    for stream in streams {
        let mut out = Vec::new();
        assert!(decode(stream, &mut out).unwrap());
        assert!(out == sample);
        // Whatever comes in pieces gives the same.
        out.clear();
        assert!(decode(Pieces(stream), &mut out).unwrap());
        assert!(out == sample);
        // What follows a stream is no part of it.
        assert!(!decode(&[stream, b"x"].concat()[..], &mut out).unwrap());
        for cut in (0..stream.len()).step_by(97) {
            let error = decode(&stream[..cut], &mut Vec::new()).unwrap_err();
            assert_eq!(error.kind(), ErrorKind::UnexpectedEof, "{cut}");
        }
        // Damage never does worse than to give an error or other bytes.
        for at in (0..stream.len()).step_by(31) {
            let mut bad = stream.to_vec();
            bad[at] ^= 1 << (at % 8);
            let _ = decode(&bad[..], &mut std::io::sink());
        }
    }
}
/// A stream that is written by hand, each field as its value and its bits, and None
/// for the way to the next byte.
fn written(fields: &[Option<(usize, usize)>]) -> Vec<u8> {
    let mut bits = Vec::new();
    for field in fields {
        match field {
            Some((value, width)) => bits.extend((0..*width).map(|i| value >> i & 1)),
            None => bits.resize(bits.len().next_multiple_of(8), 0),
        }
    }
    let byte = |bits: &[usize]| bits.iter().rev().fold(0, |sum, bit| sum << 1 | *bit as u8);
    bits.chunks(8).map(byte).collect()
}
/// A long stream takes no more memory when its input comes in small pieces, each
/// of them good for less than goes out at once.
#[test]
fn memory_of_a_slow_stream() {
    const EACH: usize = 60_000;
    const COUNT: usize = 100;
    let header = [
        // A window of 64 KiB, and the last meta-block, with 6 digits of its size.
        (0, 1),
        (1, 2),
        (2, 2),
        (EACH * COUNT - 1, 24),
        // One type of block in each category, no direct distances, one mode, and
        // one code for literals and for distances.
        (0, 3 + 6 + 2 + 2),
        // Codes of one symbol, which take no bits: the literal, the command for 4
        // literals and a copy with 24 more bits of length, and the last distance.
        (1, 4),
        (usize::from(b'a'), 8),
        (1, 4),
        (384 + (4 << 3) + 7, 10),
        (1, 4),
        (0, 6),
    ];
    let command = (EACH - 4 - COPIES[23].1, 24);
    let fields: Vec<_> = header
        .into_iter()
        .chain([command; COUNT])
        .map(Some)
        .collect();
    let input = written(&fields);
    let mut out = Vec::new();
    let mut stream = Stream::open(Pieces(&input), &mut out).unwrap();
    assert!(stream.block().unwrap());
    let kept = stream.output.data.len();
    assert!(kept < 2 * PART + EACH, "{kept}");
    stream.output.send().unwrap();
    assert!(out == [b'a'; EACH * COUNT]);
}
/// The rules about headers, metadata, and the end.
#[test]
fn small_streams() {
    fn decoded(fields: &[Option<(usize, usize)>]) -> std::result::Result<Vec<u8>, ErrorKind> {
        let mut out = Vec::new();
        let whole = decode(&written(fields)[..], &mut out).map_err(|e| e.kind())?;
        assert!(whole);
        Ok(out)
    }
    let invalid = Err(ErrorKind::InvalidData);
    let (window, end) = (Some((0, 1)), Some((3, 2)));
    assert_eq!(decoded(&[window, end]), Ok(Vec::new()));
    // The bits after the end have to be zero.
    assert_eq!(decoded(&[window, end, Some((1, 1))]), invalid);
    // One of the bit patterns for the window has no meaning.
    assert_eq!(decoded(&[Some((0b001_0001, 7)), end]), invalid);
    // Two bytes of metadata, and then three as they are.
    let metadata = |reserved, size: usize, width| {
        let head = [Some((3 << 1, 3)), Some((reserved, 1)), Some((width, 2))];
        [&head[..], &[Some((size - 1, 8 * width)), None]].concat()
    };
    let text = |text: &[u8]| {
        text.iter()
            .map(|b| Some((usize::from(*b), 8)))
            .collect::<Vec<_>>()
    };
    let stored = [Some((0, 3)), Some((2, 16)), Some((1, 1)), None];
    let all = |metadata: Vec<_>| {
        [
            &[window],
            &metadata[..],
            &text(b"ab"),
            &stored,
            &text(b"xyz"),
            &[end],
        ]
        .concat()
    };
    assert_eq!(decoded(&all(metadata(0, 2, 1))), Ok(b"xyz".to_vec()));
    assert_eq!(decoded(&all(metadata(1, 2, 1))), invalid);
    // The size has no byte more than it needs.
    assert_eq!(decoded(&all(metadata(0, 2, 2))), invalid);
    let cut = all(metadata(0, 2, 1));
    let cut = &cut[..cut.len() - 2];
    assert_eq!(decoded(cut), Err(ErrorKind::UnexpectedEof));
}
