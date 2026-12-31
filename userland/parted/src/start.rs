//! What a PC runs from the first sector of a disk with a DOS table: it starts the active partition.

/// How much of the sector is for code. The number of the disk and the table are behind it.
pub const ROOM: usize = 440;

/// The code, for an 8086 up to the question about the firmware, and for a 386 from there on.
#[rustfmt::skip]
const CODE: &[&[u8]] = &[
    // The firmware reads this sector to 0x7c00, and gives the number of the drive in dl. The first sector of the
    // partition goes to the same place, so this one moves to 0x600.
    &[0xfa], // cli
    &[0x31, 0xc0], // xor ax, ax
    &[0x8e, 0xd0], // mov ss, ax
    &[0xbc, 0x00, 0x7c], // mov sp, 0x7c00
    &[0xfb], // sti
    &[0xfc], // cld
    &[0x8e, 0xd8], // mov ds, ax
    &[0x8e, 0xc0], // mov es, ax
    &[0x89, 0xe6], // mov si, sp
    &[0xbf, 0x00, 0x06], // mov di, 0x600
    &[0xb9, 0x00, 0x01], // mov cx, 0x100
    &[0xf3, 0xa5], // rep movsw
    &[0xea, 0x1d, 0x06, 0x00, 0x00], // jmp 0:moved
    // A number below 0x80 is that of no disk.
    &[0x84, 0xd2], // moved: test dl, dl
    &[0x78, 0x02], // js has_drive
    &[0xb2, 0x80], // mov dl, 0x80
    // Find the active one of the four partitions.
    &[0xbd, 0xbe, 0x07], // has_drive: mov bp, 0x7be
    &[0xb1, 0x04], // mov cl, 4
    &[0x80, 0x7e, 0x00, 0x80], // next: cmp byte [bp], 0x80
    &[0x74, 0x0a], // je found
    &[0x83, 0xc5, 0x10], // add bp, 16
    &[0xe2, 0xf5], // loop next
    &[0xbe, 0xa2, 0x06], // mov si, no_active
    &[0xeb, 0x59], // jmp short say
    // Ask whether the firmware reads by the number of the sector.
    &[0xb4, 0x41], // found: mov ah, 0x41
    &[0xbb, 0xaa, 0x55], // mov bx, 0x55aa
    &[0x52], // push dx
    &[0xcd, 0x13], // int 0x13
    &[0x5a], // pop dx
    &[0x72, 0x29], // jc by_cylinder
    &[0x81, 0xfb, 0x55, 0xaa], // cmp bx, 0xaa55
    &[0x75, 0x23], // jne by_cylinder
    &[0xf6, 0xc1, 0x01], // test cl, 1
    &[0x74, 0x1e], // jz by_cylinder
    // One sector, to 0x7c00, from the number in the table.
    &[0x6a, 0x00], // push 0
    &[0x6a, 0x00], // push 0
    &[0xff, 0x76, 0x0a], // push word [bp+10]
    &[0xff, 0x76, 0x08], // push word [bp+8]
    &[0x6a, 0x00], // push 0
    &[0x68, 0x00, 0x7c], // push 0x7c00
    &[0x6a, 0x01], // push 1
    &[0x6a, 0x10], // push 16
    &[0x89, 0xe6], // mov si, sp
    &[0xb4, 0x42], // mov ah, 0x42
    &[0xcd, 0x13], // int 0x13
    &[0xbc, 0x00, 0x7c], // mov sp, 0x7c00
    &[0x73, 0x13], // jnc loaded
    // Otherwise by its cylinder, head, and sector in the table.
    &[0xb8, 0x01, 0x02], // by_cylinder: mov ax, 0x201
    &[0xbb, 0x00, 0x7c], // mov bx, 0x7c00
    &[0x8b, 0x4e, 0x02], // mov cx, [bp+2]
    &[0x8a, 0x76, 0x01], // mov dh, [bp+1]
    &[0xcd, 0x13], // int 0x13
    &[0xbe, 0xc7, 0x06], // mov si, no_read
    &[0x72, 0x12], // jc say
    // Give over to it, with the drive in dl and the partition in si, if it has the mark of a boot sector.
    &[0xbe, 0xec, 0x06], // loaded: mov si, no_system
    &[0x81, 0x3e, 0xfe, 0x7d, 0x55, 0xaa], // cmp word [0x7dfe], 0xaa55
    &[0x75, 0x07], // jne say
    &[0x89, 0xee], // mov si, bp
    &[0xea, 0x00, 0x7c, 0x00, 0x00], // jmp 0:0x7c00
    // Show the text at si, and stop.
    &[0xac], // say: lodsb
    &[0x84, 0xc0], // test al, al
    &[0x74, 0x09], // jz stop
    &[0xb4, 0x0e], // mov ah, 0x0e
    &[0xbb, 0x07, 0x00], // mov bx, 7
    &[0xcd, 0x10], // int 0x10
    &[0xeb, 0xf2], // jmp short say
    &[0xf4], // stop: hlt
    &[0xeb, 0xfd], // jmp short stop
    b"No partition of this disk is active.\0", // no_active, at 0x6a2
    b"The active partition cannot be read.\0", // no_read, at 0x6c7
    b"The active partition has no boot sector.\0", // no_system, at 0x6ec
];

/// The code, and zeros behind it.
pub fn code() -> Vec<u8> {
    let mut all = CODE.concat();
    all.resize(ROOM, 0);
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How the firmware of a machine reads.
    #[derive(Clone, Copy, PartialEq)]
    enum Reads {
        Both,
        ByCylinder,
        Nothing,
    }

    /// As much of a processor as the code needs. The registers are ax, cx, dx, bx, sp, bp, si, and di.
    struct Machine {
        memory: Vec<u8>,
        r: [u16; 8],
        zero: bool,
        sign: bool,
        carry: bool,
        reads: Reads,
        shown: String,
    }

    impl Machine {
        fn word(&self, at: usize) -> u16 {
            u16::from_le_bytes([self.memory[at], self.memory[at + 1]])
        }
        fn push(&mut self, value: u16) {
            self.r[4] = self.r[4].wrapping_sub(2);
            let at = self.r[4] as usize;
            self.memory[at..at + 2].copy_from_slice(&value.to_le_bytes());
        }
        /// An 8-bit register: al, cl, dl, bl, ah, ch, dh, and bh.
        fn low(&self, n: usize) -> u8 {
            self.r[n % 4].to_le_bytes()[n / 4]
        }
        fn set_low(&mut self, n: usize, value: u8) {
            let mut both = self.r[n % 4].to_le_bytes();
            both[n / 4] = value;
            self.r[n % 4] = u16::from_le_bytes(both);
        }
        fn see(&mut self, value: u8) {
            [self.zero, self.sign, self.carry] = [value == 0, value & 0x80 != 0, false];
        }

        /// The firmware. DISK gives a sector by its number, and by its cylinder, head, and sector.
        fn interrupt(&mut self, number: u8, disk: &mut dyn FnMut([u64; 3]) -> Vec<u8>) {
            if number == 0x10 {
                assert_eq!(self.low(4), 0x0e);
                self.shown.push(self.low(0) as char);
                return;
            }
            assert_eq!(number, 0x13);
            let function = self.low(4);
            self.carry = self.reads == Reads::Nothing || self.reads == Reads::ByCylinder && function != 2;
            if self.carry {
                return;
            }
            let (to, sector) = match function {
                0x41 => {
                    assert_eq!(self.r[3], 0x55aa);
                    [self.r[3], self.r[1], self.r[2]] = [0xaa55, 1, 0xffff];
                    return;
                }
                0x42 => {
                    let packet = self.memory[self.r[6] as usize..][..16].to_vec();
                    assert_eq!(packet[..4], [16, 0, 1, 0]);
                    let number = u64::from_le_bytes(packet[8..].try_into().unwrap());
                    (0x7c00, disk([number, self.low(2).into(), 0]))
                }
                _ => {
                    assert_eq!(self.r[0], 0x201);
                    let place = u32::from(self.r[1]) | u32::from(self.low(6)) << 16;
                    (self.r[3] as usize, disk([place.into(), self.low(2).into(), 1]))
                }
            };
            self.memory[to..to + 512].copy_from_slice(&sector);
        }

        /// Run until the code gives over to what it has read, or stops.
        fn run(&mut self, disk: &mut dyn FnMut([u64; 3]) -> Vec<u8>) -> bool {
            let mut at = 0x7c00;
            for _ in 0..2000 {
                let b: [u8; 6] = self.memory[at..at + 6].try_into().unwrap();
                let [low, high] = [1, 2].map(|k| u16::from_le_bytes([b[k], b[k + 1]]));
                let near = |size: usize| (at + size).wrapping_add_signed(b[size - 1] as i8 as isize);
                let to = b[1] as usize & 7;
                let beside = self.r[5] as usize + b[2] as usize;
                at = match b[0] {
                    0xfa | 0xfb | 0xfc => at + 1,
                    // Every segment is at 0.
                    0x8e => {
                        assert_eq!(self.r[to], 0);
                        at + 2
                    }
                    0x31 => {
                        assert_eq!(b[1], 0xc0);
                        self.r[0] = 0;
                        at + 2
                    }
                    0xb8..=0xbf => {
                        self.r[b[0] as usize - 0xb8] = low;
                        at + 3
                    }
                    0xb0..=0xb7 => {
                        self.set_low(b[0] as usize - 0xb0, b[1]);
                        at + 2
                    }
                    0x89 => {
                        self.r[to] = self.r[(b[1] >> 3) as usize & 7];
                        at + 2
                    }
                    0x8b => {
                        assert_eq!(b[1], 0x4e);
                        self.r[1] = self.word(beside);
                        at + 3
                    }
                    0x8a => {
                        assert_eq!(b[1], 0x76);
                        self.set_low(6, self.memory[beside]);
                        at + 3
                    }
                    0xf3 => {
                        assert_eq!(b[1], 0xa5);
                        let [from, to, count] = [self.r[6], self.r[7], self.r[1] * 2].map(usize::from);
                        self.memory.copy_within(from..from + count, to);
                        self.r[1] = 0;
                        at + 2
                    }
                    0x84 => {
                        assert_eq!(b[1] >> 3 & 7, b[1] & 7);
                        self.see(self.low(to));
                        at + 2
                    }
                    0xf6 => {
                        self.see(self.low(to) & b[2]);
                        at + 3
                    }
                    0x80 => {
                        assert_eq!([b[1], b[2]], [0x7e, 0]);
                        self.zero = self.memory[beside] == b[3];
                        at + 4
                    }
                    0x81 if b[1] == 0xfb => {
                        self.zero = self.r[3] == high;
                        at + 4
                    }
                    0x81 => {
                        self.zero = self.word(high as usize) == u16::from_le_bytes([b[4], b[5]]);
                        at + 6
                    }
                    0x83 => {
                        assert_eq!(b[1], 0xc5);
                        self.r[5] += u16::from(b[2]);
                        at + 3
                    }
                    0x72 if self.carry => near(2),
                    0x73 if !self.carry => near(2),
                    0x74 if self.zero => near(2),
                    0x75 if !self.zero => near(2),
                    0x78 if self.sign => near(2),
                    0x72..=0x75 | 0x78 => at + 2,
                    0xe2 => {
                        self.r[1] -= 1;
                        if self.r[1] != 0 { near(2) } else { at + 2 }
                    }
                    0xeb => near(2),
                    0xea if low == 0x7c00 => return true,
                    0xea => low as usize,
                    0x52 => {
                        self.push(self.r[2]);
                        at + 1
                    }
                    0x5a => {
                        self.r[2] = self.word(self.r[4] as usize);
                        self.r[4] += 2;
                        at + 1
                    }
                    0x6a => {
                        self.push(b[1].into());
                        at + 2
                    }
                    0x68 => {
                        self.push(low);
                        at + 3
                    }
                    0xff => {
                        assert_eq!(b[1], 0x76);
                        self.push(self.word(beside));
                        at + 3
                    }
                    0xcd => {
                        self.interrupt(b[1], disk);
                        at + 2
                    }
                    0xac => {
                        self.set_low(0, self.memory[self.r[6] as usize]);
                        self.r[6] += 1;
                        at + 1
                    }
                    0xf4 => return false,
                    other => panic!("{other:#x} at {at:#x}"),
                };
            }
            panic!("the code goes on without an end");
        }
    }

    /// Start from a disk whose active partition is ACTIVE, and tell what is read, whether that
    /// runs, what the screen shows, and what dl and si are.
    fn start(active: Option<usize>, reads: Reads, drive: u8, mark: u8) -> (Vec<[u64; 3]>, bool, String, [u16; 2]) {
        let mut machine = Machine {
            memory: vec![0xee; 0x10000],
            r: [0x1234, 0x5678, 0x9a00 | u16::from(drive), 3, 0x400, 5, 6, 7],
            zero: false,
            sign: false,
            carry: false,
            reads,
            shown: String::new(),
        };
        let mut sector = code();
        sector.resize(512, 0);
        for i in 0..4 {
            let flag = if active == Some(i) { 0x80 } else { 0 };
            let entry = [flag, 7 + i as u8, 0x41, 3, 0x83, 254, 255, 255, 0x78, 0x56, 0x34, i as u8, 1, 0, 0, 0];
            sector[446 + i * 16..][..16].copy_from_slice(&entry);
        }
        sector[510..].copy_from_slice(&[0x55, 0xaa]);
        machine.memory[0x7c00..0x7e00].copy_from_slice(&sector);
        let mut read = Vec::new();
        let runs = machine.run(&mut |what| {
            read.push(what);
            let mut sector = vec![0x90; 512];
            sector[510..].copy_from_slice(&[0x55, mark]);
            sector
        });
        assert!(!runs || machine.memory[0x7c00] == 0x90);
        (read, runs, machine.shown, [machine.r[2] & 0xff, machine.r[6]])
    }

    #[test]
    fn the_active_partition_is_started() {
        assert!(CODE.concat().len() <= ROOM);
        for i in 0..4 {
            // By the number of the sector, or else by the cylinder, the head, and the sector.
            let entry = 0x7be + 16 * i as u16;
            let done = start(Some(i), Reads::Both, 0x81, 0xaa);
            assert_eq!(done, (vec![[0x345678 | (i as u64) << 24, 0x81, 0]], true, String::new(), [0x81, entry]));
            let done = start(Some(i), Reads::ByCylinder, 0, 0xaa);
            assert_eq!(done, (vec![[0x70341 + ((i as u64) << 16), 0x80, 1]], true, String::new(), [0x80, entry]));
        }
        let shown = |active, reads, mark| {
            let (_, runs, shown, _) = start(active, reads, 0x80, mark);
            (runs, shown)
        };
        let stops = |text: &str| (false, text.to_string());
        assert_eq!(shown(None, Reads::Both, 0xaa), stops("No partition of this disk is active."));
        assert_eq!(shown(Some(1), Reads::Nothing, 0xaa), stops("The active partition cannot be read."));
        assert_eq!(shown(Some(1), Reads::Both, 0), stops("The active partition has no boot sector."));
    }
}
