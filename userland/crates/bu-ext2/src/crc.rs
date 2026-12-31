//! The checksums of the ext4 format: CRC-32C, and the CRC-16 of the older
//! group descriptors. Both run on a state the caller starts, with nothing
//! inverted at the end, as "Checksums" in the kernel.org ext4 documentation
//! describes them.

const fn table(polynomial: u32) -> [u32; 256] {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut state = byte as u32;
        let mut bit = 0;
        while bit < 8 {
            state = (state >> 1) ^ if state & 1 != 0 { polynomial } else { 0 };
            bit += 1;
        }
        table[byte] = state;
        byte += 1;
    }
    table
}
/// The table of a byte that is followed by as many others as the index says.
static CASTAGNOLI: [[u32; 256]; 8] = {
    let mut tables = [table(0x82f6_3b78); 8];
    let mut at = 1;
    while at < 8 {
        let mut byte = 0;
        while byte < 256 {
            let state = tables[at - 1][byte];
            tables[at][byte] = (state >> 8) ^ tables[0][(state & 255) as usize];
            byte += 1;
        }
        at += 1;
    }
    tables
};
static ANSI: [u32; 256] = table(0xa001);
/// By the highest bit first.
static IEEE: [u32; 256] = {
    let mut table = [0; 256];
    let mut byte = 0;
    while byte < 256 {
        let mut state = (byte as u32) << 24;
        let mut bit = 0;
        while bit < 8 {
            state = (state << 1) ^ if state >> 31 != 0 { 0x04c1_1db7 } else { 0 };
            bit += 1;
        }
        table[byte] = state;
        byte += 1;
    }
    table
};

fn run(table: &[u32; 256], state: u32, data: &[u8]) -> u32 {
    data.iter().fold(state, |state, &byte| {
        (state >> 8) ^ table[(state as u8 ^ byte) as usize]
    })
}
/// Continue a CRC-32C, which starts at `u32::MAX`.
pub fn crc32c(state: u32, data: &[u8]) -> u32 {
    // A volume can have gigabytes of them.
    match bu_sys::cpu::fold::<0x82f6_3b78>(state.into(), data) {
        Some((word, rest)) => tables(tables(0, &word), rest),
        None => tables(state, data),
    }
}
fn tables(state: u32, data: &[u8]) -> u32 {
    let (eights, rest) = data.as_chunks::<8>();
    let state = eights.iter().fold(state, |state, eight| {
        let all = u64::from_le_bytes(*eight) ^ u64::from(state);
        let bytes = all.to_le_bytes();
        (0..8).fold(0, |sum, i| sum ^ CASTAGNOLI[7 - i][usize::from(bytes[i])])
    });
    run(&CASTAGNOLI[0], state, rest)
}
/// Continue a CRC-16, which starts at 0xffff.
pub fn crc16(state: u32, data: &[u8]) -> u32 {
    run(&ANSI, state, data)
}
/// Continue a CRC-32 that takes the highest bit of each byte first. It starts at
/// `u32::MAX`.
pub fn crc32_be(state: u32, data: &[u8]) -> u32 {
    data.iter().fold(state, |state, &byte| {
        (state << 8) ^ IEEE[((state >> 24) as u8 ^ byte) as usize]
    })
}

/// The checksum of an inode, whose own field counts as zero. The state is that
/// of the whole filesystem. A small inode keeps the lower half.
pub fn inode_sum(state: u32, number: usize, inode: &[u8]) -> usize {
    let long = inode.len() > 128 && inode[128] >= 4;
    let state = crc32c(state, &(number as u32).to_le_bytes());
    let state = crc32c(crc32c(state, &inode[100..104]), &inode[..0x7c]);
    let mut sum = crc32c(state, &[0, 0]);
    if long {
        sum = crc32c(crc32c(sum, &inode[0x7e..0x82]), &[0, 0]);
    }
    let sum = crc32c(sum, &inode[if long { 0x84 } else { 0x7e }..]);
    (sum & if long { u32::MAX } else { 0xffff }) as usize
}
/// The checksum of a group descriptor, whose own field counts as zero.
pub fn group_sum(state: u32, group: usize, d: &[u8]) -> usize {
    let state = crc32c(state, &(group as u32).to_le_bytes());
    let state = crc32c(crc32c(state, &d[..30]), &[0, 0]);
    crc32c(state, &d[32..]) as usize & 0xffff
}
/// The older checksum of a group descriptor, which passes over its own field.
pub fn group_sum_16(uuid: &[u8], group: usize, d: &[u8]) -> usize {
    let state = crc16(crc16(0xffff, uuid), &(group as u32).to_le_bytes());
    crc16(crc16(state, &d[..30]), &d[32..]) as usize
}

#[test]
fn the_instruction_and_the_tables_agree() {
    let data: Vec<u8> = (0..600u32)
        .map(|i| (i.wrapping_mul(0x9e37_79b1) >> 24) as u8)
        .collect();
    for start in 0..9 {
        for end in start..data.len() {
            let bytes = &data[start..end];
            assert_eq!(
                crc32c(0x1234_5678, bytes),
                tables(0x1234_5678, bytes),
                "{start}..{end}"
            );
        }
    }
}

#[test]
fn the_published_check_values() {
    // "crc32c", "arc", and "mpeg-2" with their usual input, in the catalogue of
    // parametrised CRC algorithms. The first one inverts its result.
    assert_eq!(!crc32c(u32::MAX, b"123456789"), 0xe306_9283);
    // The one that RFC 3720 gives for 32 bytes of ones.
    assert_eq!(!crc32c(u32::MAX, &[255; 32]), 0x62a8_ab43);
    assert_eq!(crc16(0, b"123456789"), 0xbb3d);
    assert_eq!(crc32_be(u32::MAX, b"123456789"), 0x0376_e6e7);
}
