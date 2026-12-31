use bu_hash::new;

#[test]
fn lengths() {
    for (name, bits) in [
        ("sha3", 128),
        ("sha256", 256),
        ("blake2b", 7),
        ("blake2b", 520),
    ] {
        assert!(new(name, Some(bits)).is_none());
    }
    assert_eq!(new("blake2b", Some(8)).unwrap().finish().len(), 1);
}

// The first two test values that RIPEMD-160 was published with.
#[test]
fn ripemd() {
    for (text, right) in [
        ("", "9c1185a5c5e9fc54612808977ee8f548b2258d31"),
        ("abc", "8eb208f7e05d987a9b044a8e98c6b087f15a0bfc"),
    ] {
        let mut own = new("ripemd160", None).unwrap();
        own.update(text.as_bytes());
        let own: String = own.finish().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(own, right);
    }
}

// FIPS 180-4 padding spills into a second block at 56 and 112 bytes.
// NIST Secure Hash examples and RFC 6234 section 8.
#[test]
fn padding() {
    let mut short = new("sha1", None).unwrap();
    short.update(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq");
    assert_eq!(
        short.finish(),
        [
            0x84, 0x98, 0x3e, 0x44, 0x1c, 0x3b, 0xd2, 0x6e, 0xba, 0xae, 0x4a, 0xa1, 0xf9, 0x51,
            0x29, 0xe5, 0xe5, 0x46, 0x70, 0xf1
        ]
    );
    let mut long = new("sha384", None).unwrap();
    for start in b'a'..=b'n' {
        long.update(&(start..start + 8).collect::<Vec<_>>());
    }
    assert_eq!(
        long.finish(),
        [
            0x09, 0x33, 0x0c, 0x33, 0xf7, 0x11, 0x47, 0xe8, 0x3d, 0x19, 0x2f, 0xc7, 0x82, 0xcd,
            0x1b, 0x47, 0x53, 0x11, 0x1b, 0x17, 0x3b, 0x3b, 0x05, 0xd2, 0x2f, 0xa0, 0x80, 0x86,
            0xe3, 0xb0, 0xf7, 0x12, 0xfc, 0xc7, 0xc7, 0x1a, 0x55, 0x7e, 0x2d, 0xb9, 0x66, 0xc3,
            0xe9, 0xfa, 0x91, 0x74, 0x60, 0x39
        ]
    );
}

#[test]
fn million_a() {
    let mut hash = new("sha256", None).unwrap();
    for _ in 0..1000 {
        hash.update(&[b'a'; 1000]);
    }
    assert_eq!(
        hash.finish(),
        [
            0xcd, 0xc7, 0x6e, 0x5c, 0x99, 0x14, 0xfb, 0x92, 0x81, 0xa1, 0xc7, 0xe2, 0x84, 0xd7,
            0x3e, 0x67, 0xf1, 0x80, 0x9a, 0x48, 0xa4, 0x97, 0x20, 0x0e, 0x04, 0x6d, 0x39, 0xcc,
            0xc7, 0x11, 0x2c, 0xd0
        ]
    );
}

// NIST's examples of the truncated ones, that of RFC 7693 appendix B, and the two of
// draft-sca-cfrg-sm3-02 appendix A.
#[test]
fn published_values() {
    let long = "abcd".repeat(16);
    for (name, text, right) in [
        (
            "sha512-224",
            "abc",
            "4634270f707b6a54daae7530460842e20e37ed265ceee9a43e8924aa",
        ),
        (
            "sha512-256",
            "abc",
            "53048e2681941ef99b2e29b76b4c7dabe4c2d0c634fc6d46e0e2f13107e7af23",
        ),
        (
            "blake2s",
            "abc",
            "508c5e8c327c14e2e1a72ba34eeb452f37458b209ed63a294d999b4c86675982",
        ),
        (
            "sm3",
            "abc",
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0",
        ),
        (
            "sm3",
            &long,
            "debe9ff92275b8a138604889c18e5a4d6fdb70e5387e5765293dcba39c0c5732",
        ),
    ] {
        let mut hash = new(name, None).unwrap();
        hash.update(text.as_bytes());
        let hex: String = hash.finish().iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, right, "{name}");
    }
}

/// However the input is cut, and wherever it lies in memory, the hash is the same. A single byte at a
/// time takes the way of one block, and a whole input that of many.
#[test]
fn any_pieces() {
    let mut seed = 926u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        (seed >> 16) as usize
    };
    let data: Vec<u8> = std::iter::repeat_with(|| random() as u8)
        .take(5000)
        .collect();
    let around = |n: usize| [n - 1, n, n + 1];
    let sizes = [0, 1].into_iter().chain(
        [55, 63, 111, 127, 256, 512, 1024, 1152, 2048, 4096]
            .into_iter()
            .flat_map(around),
    );
    for size in sizes {
        for name in [
            "bsd",
            "sysv",
            "crc",
            "crc32b",
            "md5",
            "ripemd160",
            "sha1",
            "sha224",
            "sha256",
            "sha384",
            "sha512",
            "blake2b",
            "blake2s",
            "sm3",
        ] {
            let start = random() % 64;
            let text = &data[start..start + size];
            let mut bytes = new(name, None).unwrap();
            text.chunks(1).for_each(|byte| bytes.update(byte));
            let right = bytes.finish();
            let mut whole = new(name, None).unwrap();
            whole.update(text);
            assert_eq!(whole.finish(), right, "{name}, {size} bytes at {start}");
            for _ in 0..4 {
                let mut hash = new(name, None).unwrap();
                let mut rest = text;
                while !rest.is_empty() {
                    let (piece, more) = rest.split_at((random() % 1500).min(rest.len()));
                    hash.update(piece);
                    rest = more;
                }
                assert_eq!(hash.finish(), right, "{name}, {size} bytes in pieces");
            }
        }
    }
}
