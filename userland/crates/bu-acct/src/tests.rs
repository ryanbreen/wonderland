use super::*;

/// A record laid out field by field, as acct(5) describes version 3.
pub(crate) fn raw(comm: &[u8], flag: u8, tty: u16, uid: u32, btime: u32, times: [u16; 8]) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[0] = flag;
    r[1] = 3;
    r[2..4].copy_from_slice(&tty.to_le_bytes());
    r[4..8].copy_from_slice(&256u32.to_le_bytes());
    r[8..12].copy_from_slice(&uid.to_le_bytes());
    r[12..16].copy_from_slice(&7u32.to_le_bytes());
    r[16..20].copy_from_slice(&100u32.to_le_bytes());
    r[20..24].copy_from_slice(&1u32.to_le_bytes());
    r[24..28].copy_from_slice(&btime.to_le_bytes());
    r[28..32].copy_from_slice(&150.5f32.to_le_bytes());
    for (i, t) in times.iter().enumerate() {
        r[32 + 2 * i..34 + 2 * i].copy_from_slice(&t.to_le_bytes());
    }
    r[48..48 + comm.len()].copy_from_slice(comm);
    r
}

#[test]
fn comp_t_scales_the_mantissa_by_eights() {
    assert_eq!(comp_t(8191), 8191);
    assert_eq!(comp_t((1 << 13) | 1024), 8192);
    assert_eq!(comp_t((2 << 13) | 300), 19200);
    assert_eq!(comp_t(0xffff), 8191 << 21);
}

#[test]
fn records_parse_every_field_and_drop_a_partial_tail() {
    let one = raw(b"make", AFORK | AXSIG, 0x8801, 4000000, 1700000000, [7, 3, 1024, 12, 5, 50, 2, 1]);
    let mut data = one.to_vec();
    data.extend_from_slice(&[1, 2, 3]);
    let (records, partial) = records(&data);
    assert!(partial);
    let r = &records[0];
    assert_eq!(
        (r.flag, r.version, r.tty, r.exitcode, r.uid, r.gid, r.pid, r.ppid, r.btime, r.etime),
        (0x11, 3, (0x88, 1), 256, 4000000, 7, 100, 1, 1700000000, 150.5)
    );
    assert_eq!(
        [r.utime, r.stime, r.mem, r.io, r.rw, r.minflt, r.majflt, r.swaps],
        [7, 3, 1024, 12, 5, 50, 2, 1]
    );
    assert_eq!(r.comm, b"make");
    assert_eq!(r.flags(), " F  X");
    assert!(r.forked());
    assert_eq!(r.cpu_seconds(), 0.1);
}

#[test]
fn a_sixteen_byte_name_has_no_terminator() {
    let r = Record::parse(&raw(b"abcdefghijklmnop", ASU | ACORE, 0, 0, 0, [0; 8]));
    assert_eq!(r.comm, b"abcdefghijklmnop");
    assert_eq!(r.flags(), "S  D ");
    assert_eq!(shown_name(b"a\x01b\n"), b"a?b?");
}

#[test]
fn terminals_are_named_by_major() {
    let mut t = Terminals::without_dev();
    assert_eq!(t.name((0, 0)), b"__");
    assert_eq!(t.name((136, 2)), b"pts/2");
    assert_eq!(t.name((137, 4)), b"pts/260");
    assert_eq!(t.name((200, 1)), b"[200,1]");
}

#[test]
fn a_record_of_macos_counts_64_ticks_a_second() {
    let mut a = [0u8; APPLE_RECORD];
    a[..10].copy_from_slice(b"softwareup");
    let mut put = |at: usize, bytes: &[u8]| a[at..at + bytes.len()].copy_from_slice(bytes);
    // Two seconds of user time, a quarter of a second of system time, and 1024
    // seconds, which takes an exponent, from start to end.
    put(10, &128u16.to_ne_bytes());
    put(12, &16u16.to_ne_bytes());
    put(14, &(2u16 << 13 | 1024).to_ne_bytes());
    put(16, &1_700_000_000u32.to_ne_bytes());
    put(20, &501u32.to_ne_bytes());
    put(24, &20u32.to_ne_bytes());
    put(28, &33u16.to_ne_bytes());
    put(30, &5u16.to_ne_bytes());
    put(32, &0x1000_0123u32.to_ne_bytes());
    put(36, &[ASU | AFORK]);
    let r = Record::from_apple(&a);
    assert_eq!((&r.comm[..], r.uid, r.gid, r.btime), (&b"softwareup"[..], 501, 20, 1_700_000_000));
    assert_eq!((r.hz, r.utime, r.stime, r.etime, r.mem, r.io), (64.0, 128, 16, 65_536.0, 33, 5));
    assert_eq!(r.cpu_seconds(), 2.25);
    // A version 3 copy has ticks of 1/100 second.
    let copy = Record::parse(&r.raw);
    assert_eq!((copy.utime, copy.stime, copy.etime), (200, 25, 102_400.0));
    assert_eq!((r.tty, r.flags().as_str()), ((16, 0x123), "SF   "));
    assert_eq!(Record::parse(&r.raw).comm, r.comm);
    a[32..36].copy_from_slice(&u32::MAX.to_ne_bytes());
    assert_eq!(Record::from_apple(&a).tty, (0, 0));
    for (value, comp) in [(8191, 8191), (8192, 1 << 13 | 1024), (u64::MAX >> 4, u16::MAX)] {
        assert_eq!(packed(value), comp);
    }
    // Both files on one system, told apart by their first record.
    #[cfg(target_os = "macos")]
    {
        let (found, partial) = records(&[&a[..], &a, &[0; 3]].concat());
        assert_eq!((found.len(), partial), (2, true));
        assert_eq!(records(&raw(b"make", 0, 0, 0, 0, [0; 8])).0[0].comm, b"make");
        // Names whose second byte is 0x83.
        for name in ["フ", "ă"] {
            let mut a = a;
            a[..10].fill(0);
            a[..name.len()].copy_from_slice(name.as_bytes());
            assert_eq!(records(&[a, a].concat()).0[1].comm, name.as_bytes());
        }
    }
}

#[test]
fn byteswapping_reverses_each_field_but_not_the_name() {
    let r = Record::parse(&raw(b"ls", ASU, 0x0102, 0x01020304, 0, [0x0a0b; 8]));
    let swapped = r.byteswapped();
    assert_eq!(&swapped[2..4], &[r.raw[3], r.raw[2]]);
    assert_eq!(&swapped[8..12], &[r.raw[11], r.raw[10], r.raw[9], r.raw[8]]);
    assert_eq!(&swapped[32..34], &[r.raw[33], r.raw[32]]);
    assert_eq!(&swapped[48..64], &r.raw[48..64]);
    assert_eq!(swapped[..2], [r.raw[0], r.raw[1] ^ 0x80]);
}

/// The first record of the suite's raw-swap golden, which the reference
/// wrote with --byteswap: version 0x83, every field big-endian.
const BIG_ENDIAN: &str = "008388020000000000000000003d0901000003e9000003e86553f10045802000051400c8338806a4000003840007000063630000000000000000000000000000";

fn unhex(s: &str) -> [u8; RECORD] {
    let bytes: Vec<u8> = (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect();
    bytes.try_into().unwrap()
}

#[test]
fn the_byte_order_bit_picks_how_fields_read() {
    let big = unhex(BIG_ENDIAN);
    let r = Record::parse(&big);
    assert_eq!(r.version, 3);
    assert_eq!(
        (r.tty, r.uid, r.gid, r.pid, r.ppid, r.btime, r.etime),
        ((0x88, 2), 0, 4000001, 1001, 1000, 1700000000, 4100.0)
    );
    assert_eq!([r.utime, r.stime, r.mem, r.io], [1300, 200, 40000, 1700]);
    assert_eq!(r.comm, b"cc");
    assert_eq!(r.raw, big, "raw copies keep the bytes as stored");
    // Swapping it back gives the little-endian record, version 3.
    let little = r.byteswapped();
    assert_eq!(little[1], 3);
    assert_eq!(Record::parse(&little), Record { raw: little, ..r.clone() });
    // Raw copies use the host's order whatever the stored order, as the
    // suite's big-endian-raw and big-endian-swap cases record.
    if cfg!(target_endian = "little") {
        assert_eq!((r.native(), r.foreign()), (little, big));
        let l = Record::parse(&little);
        assert_eq!((l.native(), l.foreign()), (little, big));
    }
}

/// A record of `id` that the kernel of FreeBSD 15.2 wrote on ARM64.
#[cfg(target_os = "freebsd")]
#[test]
fn a_record_of_freebsd_says_the_same_in_version_3() {
    let hex = "0003500069640000000000000000000000000000\
               0000000000f0354500c03745a700346b00000000ea030000ea030000\
               0000000000000000ffffffffffffffff00000000500000002000000000000000";
    let bytes: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
    let (found, partial) = records(&[&bytes[..], &bytes[..40]].concat());
    assert!(partial && found.len() == 1);
    let r = &found[0];
    assert_eq!((&r.comm[..], r.uid, r.gid, r.flag, r.version), (&b"id"[..], 1002, 1002, 0, 3));
    assert_eq!((r.tty, r.utime, r.stime, r.etime, r.btime), ((0, 0), 0, 2911, 2940.0, 0x6b3400a7));
    // The same record as version 3, in hundredths of a second.
    let kept = Record::parse(&r.native());
    assert_eq!((kept.comm, kept.uid, kept.stime, kept.btime), (r.comm.clone(), 1002, 0, r.btime));
}

#[test]
fn ctime_matches_the_c_layout() {
    assert_eq!(Clock::utc().ctime(1700000000), "Tue Nov 14 22:13:20 2023");
    assert_eq!(Clock::utc().ctime(1700000000 - 10 * 86400), "Sat Nov  4 22:13:20 2023");
}

#[test]
fn atoi_reads_leading_digits() {
    for (s, n) in [("12", 12), (" -3x", -3), ("x", 0), ("+7", 7), ("", 0)] {
        assert_eq!(atoi(OsStr::new(s)), n, "{s}");
    }
}
