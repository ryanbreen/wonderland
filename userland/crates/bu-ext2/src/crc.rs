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
static CASTAGNOLI: [u32; 256] = table(0x82f6_3b78);
static ANSI: [u32; 256] = table(0xa001);

fn run(table: &[u32; 256], state: u32, data: &[u8]) -> u32 {
    data.iter().fold(state, |state, &byte| {
        (state >> 8) ^ table[(state as u8 ^ byte) as usize]
    })
}
/// Continue a CRC-32C, which starts at `u32::MAX`.
pub fn crc32c(state: u32, data: &[u8]) -> u32 {
    run(&CASTAGNOLI, state, data)
}
/// Continue a CRC-16, which starts at 0xffff.
pub fn crc16(state: u32, data: &[u8]) -> u32 {
    run(&ANSI, state, data)
}

#[test]
fn the_published_check_values() {
    // "crc32c" and "arc" with their usual input, in the catalogue of
    // parametrised CRC algorithms. The first one inverts its result.
    assert_eq!(!crc32c(u32::MAX, b"123456789"), 0xe306_9283);
    assert_eq!(crc16(0, b"123456789"), 0xbb3d);
}
