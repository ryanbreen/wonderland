use super::*;

/// A record laid out field by field, as acct(5) describes version 3.
pub(crate) fn raw(comm: &[u8], flag: u8, tty: u16, uid: u32, btime: u32, times: [u16; 8]) -> [u8; RECORD] {
    let mut r = [0u8; RECORD];
    r[0] = flag;
    r[1] = 3;
    r[2..4].copy_from_slice(&tty.to_ne_bytes());
    r[4..8].copy_from_slice(&256u32.to_ne_bytes());
    r[8..12].copy_from_slice(&uid.to_ne_bytes());
    r[12..16].copy_from_slice(&7u32.to_ne_bytes());
    r[16..20].copy_from_slice(&100u32.to_ne_bytes());
    r[20..24].copy_from_slice(&1u32.to_ne_bytes());
    r[24..28].copy_from_slice(&btime.to_ne_bytes());
    r[28..32].copy_from_slice(&150.5f32.to_ne_bytes());
    for (i, t) in times.iter().enumerate() {
        r[32 + 2 * i..34 + 2 * i].copy_from_slice(&t.to_ne_bytes());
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
        (0x11, 3, 0x8801, 256, 4000000, 7, 100, 1, 1700000000, 150.5)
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
    assert_eq!(t.name(0), b"__");
    assert_eq!(t.name(136 << 8 | 2), b"pts/2");
    assert_eq!(t.name(137 << 8 | 4), b"pts/260");
    assert_eq!(t.name(200 << 8 | 1), b"[200,1]");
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
