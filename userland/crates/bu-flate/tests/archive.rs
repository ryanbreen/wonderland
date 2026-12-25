use bu_flate::{unzip, Rest, Work};

#[test]
fn only_the_zip_descriptor_must_match_the_stream() {
    // APPNOTE 4.3.9 and 4.3.12. Change a compressed length byte, first in the
    // descriptor and then in the central directory, which has no part in this.
    let seed = include_bytes!("../../../gzip/suite/inputs/classic.in");
    for (signature, offset) in [(b"PK\x07\x08", 8), (b"PK\x01\x02", 20)] {
        let mut bytes = seed.to_vec();
        let i = bytes.windows(4).position(|s| s == signature).unwrap() + offset;
        bytes[i] ^= 1;
        let result = unzip(
            &mut bytes.as_slice(),
            &mut std::io::sink(),
            &mut Work::limited(50000),
        );
        assert_eq!(result.is_err(), signature == b"PK\x07\x08");
    }
}

#[test]
fn an_empty_entry_with_a_wide_descriptor_does_not_hide_the_next() {
    // APPNOTE 4.3.7 and 4.3.9.2: a header with bit 3 and the name "a", an empty
    // deflated stream, and a descriptor with sizes of 64 bits.
    let mut entry = b"PK\x03\x04\x2d\0\x08\0\x08\0".to_vec();
    entry.extend([0; 16]);
    entry.extend(b"\x01\0\0\0a\x03\0PK\x07\x08\0\0\0\0");
    entry.extend([2u64.to_le_bytes(), 0u64.to_le_bytes()].concat());
    for (tail, expected) in [
        (&entry[..], Rest::Entries),
        (b"PK\x01\x02", Rest::Nothing),
        (b"", Rest::Nothing),
        (b"filler", Rest::Unknown),
    ] {
        let archive = [&entry, tail].concat();
        let out = &mut std::io::sink();
        let (stats, rest) = unzip(&mut archive.as_slice(), out, &mut Work::default()).unwrap();
        assert_eq!((stats.size, rest), (0, expected));
    }
}
