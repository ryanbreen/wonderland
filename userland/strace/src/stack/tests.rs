use super::*;
use frames::Reader;

/// Where the made-up program is in memory. Its own addresses begin at 0x1000.
const BASE: u64 = 0x5000_0000;
const TOP: u64 = 0x7000_0000;

/// Bytes at an address.
struct Bytes(Vec<(u64, Vec<u8>)>);
impl Memory for Bytes {
    fn read(&mut self, address: u64, bytes: &mut [u8]) -> usize {
        for (start, there) in &self.0 {
            let Some(there) = address.checked_sub(*start).and_then(|at| there.get(at as usize..)) else {
                continue;
            };
            let count = there.len().min(bytes.len());
            bytes[..count].copy_from_slice(&there[..count]);
            return count;
        }
        0
    }
}
fn words(words: &[u64]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

/// A record of .eh_frame, filled up to 4 bytes with instructions that do nothing.
fn record(section: &mut Vec<u8>, bytes: &[u8]) {
    let length = (bytes.len() + 7) / 4 * 4 - 4;
    section.extend((length as u32).to_le_bytes());
    section.extend(bytes);
    section.resize(section.len() + length - bytes.len(), 0);
}

/// A program for one of the processors: `inner` with a frame pointer, `outer` with a frame that grows, and `begin` that
/// nobody called. A function without a record is at 0x1080.
fn program(machine: u16) -> Vec<u8> {
    let is_amd = machine == 62;
    let mut section = Vec::new();
    // The version, "zR", the factors, the return address, and addresses that count from their own place.
    let common: &[u8] = if is_amd {
        b"\0\0\0\0\x01zR\0\x01\x78\x10\x01\x1b\x0c\x07\x08\x90\x01"
    } else {
        b"\0\0\0\0\x01zR\0\x04\x78\x1e\x01\x1b\x0c\x1f\0"
    };
    record(&mut section, common);
    let functions: [(u64, u32, &[u8]); 3] = if is_amd {
        [
            // The frame is at rsp+16, with rbp at -16, and then at rbp+16.
            (0x1000, 0x10, b"\x41\x0e\x10\x86\x02\x43\x0d\x06"),
            (0x1010, 0x20, b"\x44\x0e\x30"),
            (0x1030, 0x10, b"\x07\x10"),
        ]
    } else {
        [
            // x29 and x30 are at -16 and -8, and the frame is at x29+16.
            (0x1000, 0x10, b"\x41\x0e\x10\x9d\x02\x9e\x01\x41\x0d\x1d"),
            (0x1010, 0x20, b"\x41\x0e\x20\x9d\x04\x9e\x03\x2d"),
            (0x1030, 0x10, b"\x07\x1e"),
        ]
    };
    const FRAMES: u64 = 0x400;
    let mut places = Vec::new();
    for (start, length, instructions) in functions {
        let place = section.len() as u64;
        places.push((start, FRAMES + place));
        let mut bytes = (place as u32 + 4).to_le_bytes().to_vec();
        bytes.extend((start.wrapping_sub(FRAMES + place + 8) as u32).to_le_bytes());
        bytes.extend(length.to_le_bytes());
        bytes.push(0);
        bytes.extend(instructions);
        record(&mut section, &bytes);
    }
    let mut table = b"\x01\x1b\x03\x3b\0\0\0\0\x03\0\0\0".to_vec();
    const TABLE: u64 = 0x300;
    for (start, place) in places {
        table.extend((start.wrapping_sub(TABLE) as u32).to_le_bytes());
        table.extend((place.wrapping_sub(TABLE) as u32).to_le_bytes());
    }
    let names = b"\0inner\0outer\0begin\0_ZN4shop4lookEi\0";
    let mut symbols = vec![0; 24];
    for (name, start, length) in [(1u32, 0x1000u64, 0x10u64), (7, 0x1010, 0x20), (13, 0x1030, 0x10), (19, 0x1080, 0)] {
        symbols.extend(name.to_le_bytes());
        // A global function in the first section.
        symbols.extend([0x12, 0, 1, 0]);
        symbols.extend(words(&[start, length]));
    }
    let mut file = b"\x7fELF\x02\x01\x01\0\0\0\0\0\0\0\0\0\x03\0".to_vec();
    file.extend(machine.to_le_bytes());
    file.extend(1u32.to_le_bytes());
    file.extend(words(&[0x1030, 0x40, 0x600]));
    file.extend(0u32.to_le_bytes());
    file.extend([64u16, 56, 2, 64, 3, 0].iter().flat_map(|number| number.to_le_bytes()));
    for (kind, flags, offset, length) in [(1u32, 5u32, 0u64, 0x1100u64), (0x6474_e550, 4, TABLE, table.len() as u64)] {
        file.extend(kind.to_le_bytes());
        file.extend(flags.to_le_bytes());
        file.extend(words(&[offset, offset, offset, length, length, 1]));
    }
    let mut put = |at: u64, bytes: &[u8]| {
        file.resize(file.len().max(at as usize + bytes.len()), 0);
        file[at as usize..at as usize + bytes.len()].copy_from_slice(bytes);
    };
    put(0x200, names);
    put(0x240, &symbols);
    put(TABLE, &table);
    put(FRAMES, &section);
    for (at, kind, offset, length, link) in
        [(1u64, 2u32, 0x240u64, symbols.len() as u64, 2u32), (2, 3, 0x200, names.len() as u64, 0)]
    {
        put(0x600 + at * 64 + 4, &kind.to_le_bytes());
        put(0x600 + at * 64 + 24, &words(&[offset, length]));
        put(0x600 + at * 64 + 40, &link.to_le_bytes());
    }
    put(0x10ff, &[0]);
    file
}

fn mapping(start: u64, length: u64, permissions: &[u8], path: &[u8]) -> Mapping {
    Mapping {
        start,
        end: start + length,
        permissions: permissions.to_vec(),
        offset: 0,
        device: (0, 0),
        inode: 1,
        path: path.to_vec(),
        details: Default::default(),
    }
}

/// The stack of a thread that is in the made-up program.
fn stack(file: &[u8], processor: Processor, set: &[(usize, u64)], next: u64, memory: Vec<(u64, Vec<u8>)>) -> String {
    let maps = [mapping(BASE, 0x2000, b"r-xp", b"/bin/a\nb"), mapping(TOP, 0x1000, b"rw-p", b"[stack]")];
    let machine = if processor.link.is_some() { 183 } else { 62 };
    let mut image = Image::new(Source::Memory(file.to_vec()), machine, LARGEST_SUM);
    let mut find = |_: &Mapping, _: &mut Bytes, use_image: &mut dyn FnMut(&mut Image)| {
        if let Some(image) = &mut image {
            use_image(image);
        }
    };
    let mut registers = [Some(0); COUNT];
    for &(number, value) in set {
        registers[number] = Some(value);
    }
    let mut walk = Walk { processor, registers, next, is_first: true, is_exact: false, steps: STEPS };
    let (mut out, mut memory) = (Vec::new(), Bytes(memory));
    for _ in 0..40 {
        if !walk.frame(&maps, &mut memory, &mut find, &mut out) {
            break;
        }
    }
    String::from_utf8_lossy(&out).replace("/bin/a\\012b", "F")
}

#[test]
fn records_lead_to_the_callers() {
    let expected = " > F(inner+0x8) [0x1008]\n > F(outer+0x18) [0x1028]\n > F(begin+0x8) [0x1038]\n";
    // rbp of the caller, the return address, what outer has on its stack, and its return address.
    let there = [1, BASE + 0x1028, 0, 0, 0, 0, 0, BASE + 0x1038];
    let set = [(7, TOP - 64), (6, TOP)];
    assert_eq!(stack(&program(62), AMD64, &set, BASE + 0x1008, vec![(TOP, words(&there))]), expected);
    // The return address of outer is signed.
    let there = [TOP + 16, BASE + 0x1028, 0, 0x2a << 48 | (BASE + 0x1038), 0, 0];
    let set = [(31, TOP), (29, TOP), (30, 5)];
    assert_eq!(stack(&program(183), ARM64, &set, BASE + 0x1008, vec![(TOP, words(&there))]), expected);
}

#[test]
fn a_function_without_a_record_is_left_by_its_return_address() {
    let expected = " > F(shop::look(int)+0x10) [0x1090]\n > F(begin+0x8) [0x1038]\n";
    let file = program(62);
    let there = [BASE + 0x1038];
    assert_eq!(stack(&file, AMD64, &[(7, TOP)], BASE + 0x1090, vec![(TOP, words(&there))]), expected);
    // Without a return address where the stack pointer is, the frame pointer leads on.
    let there = [3, 0, BASE + 0x1038];
    assert_eq!(stack(&file, AMD64, &[(7, TOP), (6, TOP + 8)], BASE + 0x1090, vec![(TOP, words(&there))]), expected);
    let file = program(183);
    let set = [(31, TOP), (30, BASE + 0x1038)];
    assert_eq!(stack(&file, ARM64, &set, BASE + 0x1090, vec![]), expected);
    // One that kept both registers, and still has the return address: called by `look` too, which `begin` called.
    let expected = expected.replacen(" > F(begin", " > F(shop::look(int)+0x20) [0x10a0]\n > F(begin", 1);
    let there = [TOP + 32, BASE + 0x10a0, 0, 0, 0, BASE + 0x1038];
    let set = [(31, TOP), (29, TOP), (30, BASE + 0x10a0)];
    assert_eq!(stack(&file, ARM64, &set, BASE + 0x1090, vec![(TOP, words(&there))]), expected);
}

#[test]
fn a_signal_leads_to_what_it_interrupted() {
    // A handler that is `inner`, called from where it returns to the kernel, over `begin` at its very start.
    for (processor, machine, code) in [(AMD64, 62, AMD64.returns[1]), (ARM64, 183, ARM64.returns[0])] {
        let mut file = program(machine);
        file[0x1090..0x1090 + code.len()].copy_from_slice(code);
        let mut there = words(&[TOP + 0x800, BASE + 0x1090]);
        there.resize(0x700, 0);
        let next = 16 + processor.next as usize;
        there[next..next + 8].copy_from_slice(&(BASE + 0x1030).to_le_bytes());
        let set = [(processor.frame, TOP), (processor.stack, TOP)];
        let memory = vec![(BASE, file.clone()), (TOP, there)];
        let expected = " > F(inner+0xc) [0x100c]\n > F(shop::look(int)+0x10) [0x1090]\n > F(begin+0x0) [0x1030]\n";
        assert_eq!(stack(&file, processor, &set, BASE + 0x100c, memory), expected);
    }
}

#[test]
fn expressions_are_computed() {
    let mut registers = [None; COUNT];
    (registers[7], registers[16]) = (Some(0x1000), Some(0x2b));
    let mut word = |address: u64| (address == 0x1010).then_some(77);
    let mut value = |bytes: &[u8]| evaluate(bytes, None, &registers, &mut word, &mut 5000);
    // The frame of a jump table on x86-64: rsp+8, and 8 more behind the first instruction that pushes.
    assert_eq!(value(b"\x77\x08\x80\x00\x3f\x1a\x3b\x2a\x33\x24\x22"), Some(0x1010));
    assert_eq!(value(b"\x77\x10\x06"), Some(77));
    assert_eq!(value(b"\x31\x32\x33\x17\x1c\x1c"), Some(3u64.wrapping_sub(1u64.wrapping_sub(2))));
    // Over the next number, division by zero, a register that nobody knows, and a jump without end.
    assert_eq!(value(b"\x35\x31\x28\x01\x00\x36"), Some(5));
    assert_eq!(value(b"\x31\x30\x1b"), None);
    assert_eq!(value(b"\x75\x00"), None);
    assert_eq!(value(b"\x2f\xfd\xff"), None);
}

#[test]
fn damaged_files_and_stacks_end() {
    let good = [program(183), program(62)];
    let there = words(&[TOP + 16, BASE + 0x1028, 0, BASE + 0x1038, 0, 0, TOP, BASE + 0x1090]);
    bu_damage::run("stack", 3000, 1 << 22, &good, |file| {
        for processor in [ARM64, AMD64] {
            for next in [0x1008, 0x1024, 0x1090] {
                let set = [(processor.stack, TOP), (processor.frame, TOP), (30, BASE + 0x1014)];
                let memory = vec![(BASE, file.to_vec()), (TOP, there.clone())];
                assert!(stack(file, processor, &set, BASE + next, memory).lines().count() <= 40);
            }
        }
    });
}

/// The numbers of the headers and of the tables, each with values at the ends of what it can have.
#[test]
fn no_number_of_a_file_is_too_large() {
    let there = words(&[TOP + 16, BASE + 0x1028, 0, BASE + 0x1038, 0, 0, TOP, BASE + 0x1090]);
    let mut random = bu_damage::Random(7);
    let values = [0, 1, 0x7f, 0xff, 0xffff, 0x7fff_ffff, 0xffff_ffff, 1 << 40, i64::MAX as u64, 1 << 63, u64::MAX - 8, u64::MAX];
    let good = [program(183), program(62)];
    bu_damage::run("headers", 6000, 1 << 22, &good, |changed| {
        // The changes of that test are for text. Here the good files get others.
        let mut file = good[usize::from(changed.get(18) == Some(&62))].clone();
        for _ in 0..1 + random.below(3) {
            // The file's start with its segments, the sections, the table of the records, and the records.
            let (start, end) = [(16, 0xb0), (0x600, 0x6c0), (0x300, 0x324), (0x400, 0x480)][random.below(4)];
            let at = start + random.below((end - start) / 2) * 2;
            let size = [1, 2, 4, 8][random.below(4)];
            let value = values[random.below(values.len())].to_le_bytes();
            file[at..at + size].copy_from_slice(&value[..size]);
        }
        for processor in [ARM64, AMD64] {
            for next in [0x1000, 0x1024, 0x1090] {
                let set = [(processor.stack, TOP), (processor.frame, TOP), (30, BASE + 0x1014)];
                let memory = vec![(BASE, file.clone()), (TOP, there.clone())];
                assert!(stack(&file, processor, &set, BASE + next, memory).lines().count() <= 40);
            }
        }
    });
}

/// A file of 100 GB without contents, whose tables are as long as the file, takes neither memory nor time.
#[test]
fn a_file_with_holes_is_no_burden() {
    let path = std::env::temp_dir().join(format!("strace-holes-{}", std::process::id()));
    let size = 100u64 << 30;
    let start = program(MACHINE as u16);
    let long = |changes: &[(usize, u64)]| {
        let mut file = start.clone();
        for &(at, value) in changes {
            file[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        file
    };
    let entry = 0x4000_4000_0000_ffffu64;
    let forms = [
        // The symbols, their names, and the table of the records.
        long(&[(0x640 + 32, size - 0x240)]),
        long(&[(0x680 + 32, size - 0x200)]),
        long(&[(64 + 56 + 32, size - 0x300)]),
        // Every segment that there can be, of the largest size, and the sections in the holes.
        long(&[(54, entry)]),
        long(&[(40, 1 << 36)]),
        long(&[(0x640 + 32, (1 << 27) - 8), (0x680 + 32, 1 << 27), (64 + 56 + 32, 1 << 27)]),
    ];
    for form in forms {
        std::fs::write(&path, &form).unwrap();
        let file = std::fs::File::options().read(true).write(true).open(&path).unwrap();
        file.set_len(size).unwrap();
        let start = std::time::Instant::now();
        let remote = Remote { file: file.into(), device: (0, 1), size, helper: Helper::default() };
        bu_damage::run("holes", 1, 1 << 29, &[vec![0]], |_| {
            if let Some(image) = Image::new(Source::File(remote.again()), MACHINE, LARGEST_SUM) {
                assert!(image.used <= LARGEST_SUM);
            }
        });
        assert!(start.elapsed() < std::time::Duration::from_secs(20));
    }
    std::fs::remove_file(path).unwrap();
}

/// Frame records of a function that want far more work than one of a compiler.
#[test]
fn records_have_an_end() {
    // Values that are kept and taken back again and again, and an expression that only reads.
    let kept = b"\x0a\x0b".repeat(100_000);
    let common = b"\0\0\0\0\x01zR\0\x01\x78\x10\x01\x1b\x0c\x07\x08\x90\x01";
    let mut record = b"\x1c\0\0\0\0\0\0\0\xff\0\0\0\0".to_vec();
    record.extend(kept);
    let reader = |bytes| Reader { bytes, address: 0 };
    let mut steps = STEPS;
    assert!(frames::row(reader(&record), reader(common), 8, &mut steps).is_none());
    assert_eq!(steps, 0);
    let mut steps = 1000;
    let mut word = |address: u64| Some(address);
    let expression = [&b"\x30"[..], &[6; 100]].concat();
    assert_eq!(evaluate(&expression, None, &[None; COUNT], &mut word, &mut steps), None);
    // A number that never ends.
    assert_eq!(reader(&[0x80; 100]).pointer(1, 0), None);
}

/// Who waits for a file system that does not answer goes on after a while, and does not ask it again.
#[test]
fn a_file_system_that_is_silent_is_left_out() {
    let helper = Helper::default();
    let start = std::time::Instant::now();
    let slow = || std::thread::sleep(std::time::Duration::from_secs(60));
    assert_eq!(helper.run((0, 5), slow), None);
    // The time is over for this stack, and only for the next one there is more.
    assert_eq!(helper.run((0, 6), || 2), None);
    assert!(helper.is_over());
    helper.begin();
    assert_eq!(helper.run((0, 5), || 1), None);
    assert_eq!(helper.run((0, 6), || 2), Some(2));
    assert!(!helper.is_over());
    assert!(start.elapsed() < std::time::Duration::from_secs(30));
}

/// Many parts that each come in time are no longer than one, and who took the time is left out, not who came last.
#[test]
fn all_parts_of_a_stack_have_one_limit() {
    let helper = Helper::default();
    let start = std::time::Instant::now();
    let part = |millis| move || std::thread::sleep(std::time::Duration::from_millis(millis));
    let slow = (0..100).take_while(|_| helper.run((0, 5), part(650)).is_some()).count();
    assert!((2..=4).contains(&slow), "{slow}");
    helper.begin();
    assert_eq!(helper.run((0, 5), part(0)), None);
    assert!(helper.run((0, 6), part(2500)).is_some());
    assert_eq!(helper.run((0, 7), part(2000)), None);
    helper.begin();
    assert_eq!(helper.run((0, 6), part(0)), None);
    assert!(helper.run((0, 7), part(0)).is_some());
    assert!(start.elapsed() < std::time::Duration::from_secs(30));
}

/// Tables go only when others need their room, and never those of the stack that is shown.
#[test]
fn tables_stay_while_there_is_room() {
    let file = program(MACHINE as u16);
    let one = Image::new(Source::Memory(file.clone()), MACHINE, LARGEST_SUM).unwrap().used;
    assert!(one > 0);
    let mut images = Images::new(2 * one + one / 2);
    let reads = std::cell::Cell::new(0);
    // Whether it has the names of its functions.
    let mut get = |images: &mut Images, name: &[u8]| {
        let open = || {
            reads.set(reads.get() + 1);
            Some(Source::Memory(file.clone()))
        };
        let image = images.get((name.to_vec(), (0, 1), 1), MACHINE, open).unwrap();
        (image.used == one, reads.take())
    };
    for _ in 0..3 {
        images.begin();
        get(&mut images, b"a");
        get(&mut images, b"b");
    }
    assert_eq!(get(&mut images, b"a"), (true, 0));
    // The third one has no room beside two of the same stack, which stay.
    assert_eq!(get(&mut images, b"c"), (false, 1));
    assert_eq!([get(&mut images, b"a"), get(&mut images, b"b")], [(true, 0); 2]);
    // In another stack it takes that of the one that is not needed.
    images.begin();
    assert_eq!(get(&mut images, b"b"), (true, 0));
    assert_eq!(get(&mut images, b"d"), (true, 1));
    assert_eq!(get(&mut images, b"b"), (true, 0));
    assert_eq!(get(&mut images, b"a").1, 1);
}

#[test]
fn numbers_of_the_encodings() {
    let mut reader = Reader { bytes: b"\xfc\xff\xff\xff\x7f\x80\x01\x10\0", address: 0x100 };
    assert_eq!(reader.pointer(0x1b, 0), Some(0xfc));
    assert_eq!(reader.pointer(0x39, 0x50), Some(0x4f));
    assert_eq!(reader.pointer(0x01, 0), Some(128));
    assert_eq!(reader.pointer(0x32, 1), Some(0x11));
    assert_eq!(reader.pointer(0x03, 0), None);
}
