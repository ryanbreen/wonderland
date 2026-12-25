use bu_lz4::{decode, decode_all, encode, frames, fault_of, Fault, Settings, MAGIC};
use std::io;

fn pack(data: &[u8], level: i32, size: Option<u64>, checksum: bool) -> io::Result<Vec<u8>> {
    let settings = Settings {
        level,
        size,
        checksum,
    };
    let mut out = Vec::new();
    encode(&mut { data }, &mut out, &settings).map(|()| out)
}
fn unpack(packed: &[u8]) -> Result<Vec<u8>, Fault> {
    let mut out = Vec::new();
    let rest = &mut packed.strip_prefix(&MAGIC).unwrap();
    decode(rest, &mut out).map_err(|e| fault_of(&e).unwrap())?;
    assert!(rest.is_empty());
    Ok(out)
}

/// Text, noise, long runs, and repeats that reach over blocks and over the window.
#[test]
fn every_level_gives_the_data_back() {
    let mut state = 1u32;
    let mut noise = |count: usize| -> Vec<u8> {
        let next = |_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 24) as u8
        };
        (0..count).map(next).collect()
    };
    let part = noise(50_000);
    let mut mixed: Vec<u8> = (0..40_000).flat_map(|n| format!("{n}\n").into_bytes()).collect();
    mixed.extend(&part);
    mixed.extend(vec![0; 200_000]);
    for _ in 0..12 {
        mixed.extend(&part);
        mixed.extend(noise(15_534));
    }
    mixed.extend(&part[..11]);
    for level in [-9, -1, 1, 2, 3, 9, 10, 12] {
        for data in [&mixed[..], &mixed[..65_536], &mixed[..13], b"abcdeabcdeabcde", b"a", b""] {
            let packed = pack(data, level, Some(data.len() as u64), true).unwrap();
            assert_eq!(unpack(&packed).unwrap(), data, "level {level}");
        }
    }
    let packed = pack(&mixed, 1, None, false).unwrap();
    assert!(packed.len() < mixed.len() * 3 / 4);
    assert_eq!(unpack(&packed).unwrap(), mixed);
}

#[test]
fn damage_and_wrong_sizes_are_errors() {
    let data = b"to be or not to be, that is the question to be asked";
    let packed = pack(data, 1, Some(data.len() as u64), true).unwrap();
    for cut in MAGIC.len()..packed.len() {
        assert_eq!(unpack(&packed[..cut]), Err(Fault::Truncated));
    }
    for at in MAGIC.len()..packed.len() {
        let mut bad = packed.clone();
        bad[at] ^= 0x40;
        assert!(unpack(&bad).is_err(), "byte {at}");
    }
    let short = pack(data, 1, Some(99), true).unwrap_err();
    assert_eq!(fault_of(&short), Some(Fault::Size));
}

/// Legacy frames have no end, so the size of a block tells it from the next frame.
#[test]
fn frames_follow_one_another() {
    let block = b"\x70letters";
    let legacy = [&b"\x02\x21\x4c\x18\x08\0\0\0"[..], block].concat();
    let frame = pack(b"letters", 1, None, true).unwrap();
    let skipped = b"\x5f\x2a\x4d\x18\x03\0\0\0abc";
    let all = |parts: &[&[u8]]| {
        let mut out = Vec::new();
        let result = decode_all(&mut &parts.concat()[..], &mut out);
        (out.len() / 7, result.err().and_then(|e| fault_of(&e)))
    };
    assert_eq!(all(&[]), (0, None));
    assert_eq!(all(&[&legacy, &legacy, &frame, skipped, &legacy, skipped]), (4, None));
    assert_eq!(all(&[&frame, b"other"]), (1, Some(Fault::Foreign)));
    assert_eq!(all(&[&legacy, b"other"]), (1, Some(Fault::Foreign)));
    assert_eq!(all(&[&legacy, &legacy[..10]]), (1, Some(Fault::Truncated)));
    assert_eq!(all(&[&frame, &skipped[..10]]), (1, Some(Fault::Skipped)));

    let mixed = [&skipped[..], &frame, skipped, skipped, &frame, b"other"].concat();
    let (mut rest, mut out) = (&mixed[..], Vec::new());
    assert_eq!(frames(&mut rest, &mut out).unwrap(), b"othe");
    assert_eq!((&out[..], rest), (&b"lettersletters"[..], &b"r"[..]));
    assert_eq!(frames(&mut &skipped[..], &mut out).unwrap(), b"");
}
