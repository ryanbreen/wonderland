//! Damaged tables by the thousand. The program must live through each, and write nothing but
//! tables.
use bu_part::{Partition, Scheme, Table};
use std::{
    fs::{self, File},
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

const SECTORS: usize = 256;
/// What some of the disks have grown by.
const MORE: usize = 64;
/// The disks of a round.
const ROUND: usize = 250;

/// The next number of a simple series that looks random.
fn next(seed: &mut u64) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 20) as usize
}

fn image(path: &Path, gpt: bool) -> Vec<u8> {
    let mut file = File::options().read(true).write(true).create(true).truncate(true).open(path).unwrap();
    // Nothing on the disk but the tables is zero, so that a write elsewhere shows.
    file.write_all(&vec![0xa5; SECTORS * 512]).unwrap();
    let mut table = Table::new(SECTORS, if gpt { Scheme::Gpt } else { Scheme::Dos }, 512).unwrap();
    let part = |start, size, kind: &str| Partition {
        start,
        size,
        kind: kind.into(),
        boot: false,
        uuid: bu_uuid::Uuid([start as u8; 16]),
        name: String::new(),
        attributes: 0,
        entry: None,
    };
    if gpt {
        let kind = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";
        table.slots[0] = Some(part(40, 20, kind));
        table.slots[2] = Some(part(100, 50, kind));
    } else {
        table.slots[0] = Some(part(10, 20, "83"));
        table.slots[1] = Some(part(50, 150, "5"));
        for start in [60, 90, 130] {
            table.add_logical(part(start, 10, "83")).unwrap();
        }
    }
    table.save(&mut file).unwrap();
    fs::read(path).unwrap()
}

/// Change some bytes where a table has them.
fn damage(disk: &mut [u8], gpt: bool, seed: &mut u64) {
    let records: Vec<_> = (1..SECTORS).filter(|at| disk[at * 512 + 510..][..2] == [85, 170]).collect();
    for _ in 0..next(seed) % 6 + 1 {
        let at = match (gpt, next(seed) % 8) {
            (true, 0) => 440 + next(seed) % 72,
            (true, 1 | 2) => 512 + next(seed) % 92,
            (true, 3) => (SECTORS - 1) * 512 + next(seed) % 92,
            (true, 4 | 5) => 1024 + next(seed) % 512,
            (true, _) => (SECTORS - 33) * 512 + next(seed) % 512,
            (false, 0..4) => 440 + next(seed) % 72,
            (false, _) => records[next(seed) % records.len()] * 512 + 440 + next(seed) % 72,
        };
        disk[at] = match next(seed) % 4 {
            0 => 0,
            1 => 255,
            2 => disk[at] ^ 1 << (next(seed) % 8),
            _ => next(seed) as u8,
        };
    }
    if gpt && next(seed) % 2 == 0 {
        // Numbers that are wrong although the sum is right.
        for at in [512, (SECTORS - 1) * 512] {
            let header = &mut disk[at..at + 512];
            header[16..20].fill(0);
            let sum = crc32(&header[..92]);
            header[16..20].copy_from_slice(&sum.to_le_bytes());
        }
    }
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0, |sum: u32, byte| {
        (0..8).fold(sum ^ u32::from(*byte), |sum, _| sum >> 1 ^ 0xedb8_8320 & (sum & 1).wrapping_neg())
    })
}

#[test]
fn damaged_tables_never_stop_the_program_or_leave_it_writing_elsewhere() {
    const CHANGES: [&str; 7] = [
        "rm 1",
        "mkpart primary 205s 210s\nmkpart logical 110s 112s\nmkpart x 70s 80s",
        "resizepart 3 160s\nresizepart 6 105s\nresizepart 2 220s",
        "set 5 lvm on\nset 1 boot on",
        "name 1 other\ntype 1 82",
        "rm 6\nrm 3\nmkpart logical 101s 102s",
        "disk_toggle pmbr_boot\ntoggle 1 hidden",

    ];
    let root = std::env::temp_dir().join(format!("parted-damage-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut seed = 0x5eed_cafe_f00d;
    let (mut changed, mut readable, mut grown) = (0, 0, 0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    for round in 0..40 {
        let gpt = round % 2 == 0;
        let whole = image(&root.join("whole"), gpt);
        let mut disks = Vec::new();
        let mut inputs = Vec::new();
        for i in 0..ROUND {
            let mut disk = whole.clone();
            damage(&mut disk, gpt, &mut seed);
            if next(&mut seed) % 4 == 0 {
                disk.resize((SECTORS + MORE) * 512, 0xa5);
            }
            fs::write(root.join(i.to_string()), &disk).unwrap();
            disks.push(disk);
            let answer = ["fix", "ignore", "ok", "cancel", "yes"][next(&mut seed) % 5];
            // A change is slow, because it waits for the disk.
            let change = match i % 4 {
                0 => CHANGES[next(&mut seed) % CHANGES.len()],
                _ => "unit chs\nprint free",
            };
            // An error ends the commands.
            inputs.push(format!("print free\n{change}\n{answer}\nc\nc\n"));
        }
        let run = &|i: usize| {
            let mut child = Command::new(env!("CARGO_BIN_EXE_parted"))
                // Some disks are repaired.
                .args(if i % 8 == 4 { &["-sf"][..] } else { &[] })
                .args(["-a", "none", &i.to_string()])
                .args(if i % 8 == 4 { &["name", "1", "x"][..] } else { &[] })
                .current_dir(&root)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            // The program can have ended by now.
            let _ = child.stdin.take().unwrap().write_all(inputs[i].as_bytes());
            let done = child.wait_with_output().unwrap();
            let said = String::from_utf8_lossy(&done.stderr);
            assert!(done.status.code().is_some_and(|code| code < 2), "{}: {said}", done.status);
        };
        std::thread::scope(|scope| {
            for first in 0..threads {
                scope.spawn(move || (first..ROUND).step_by(threads).for_each(run));
            }
        });
        for (i, old) in disks.iter().enumerate() {
            let path = root.join(i.to_string());
            let new = fs::read(&path).unwrap();
            assert_eq!(new.len(), old.len());
            if new == *old {
                continue;
            }
            changed += 1;
            let sectors = old.len() / 512;
            grown += usize::from(sectors > SECTORS);
            for at in (0..sectors).filter(|at| new[at * 512..][..512] != old[at * 512..][..512]) {
                let table = match gpt {
                    true => at < 34 || (SECTORS - 33..SECTORS).contains(&at) || at >= sectors - 33,
                    false => new[at * 512 + 510..][..2] == [85, 170],
                };
                assert!(table, "round {round}, disk {i}, sector {at}");
            }
            let table = Table::load(&mut File::open(&path).unwrap());
            readable += usize::from(table.is_ok_and(|table| table.is_some()));
        }
    }
    fs::remove_dir_all(&root).unwrap();
    // Many of the tables are good enough for a change, and what was written can be read.
    assert!(changed > 300 && grown > 50, "{changed}, {grown}");
    assert_eq!(changed, readable);
}
