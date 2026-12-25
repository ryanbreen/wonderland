//! A disk of 64 MiB with three logical partitions. What sfdisk shows of it is
//! what sfdisk of util-linux 2.41.5 does.
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::FileExt,
    path::PathBuf,
    process::{Command, Stdio},
};

/// The boot flag, the type, the start, and the size of a partition.
type Entry = (u8, u8, u32, u32);

struct Disk(PathBuf);

impl Disk {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("sfdisk-{name}-{}", std::process::id()));
        let f = File::create(&path).unwrap();
        f.set_len(64 << 20).unwrap();
        let records: [(u64, &[Entry]); 4] = [
            (0, &[(0x80, 0x83, 2048, 20480), (0, 5, 22528, 108544)]),
            (22528, &[(0, 0x83, 2048, 10240), (0, 5, 12288, 22528)]),
            (34816, &[(0, 0x82, 2048, 20480), (0, 5, 34816, 6144)]),
            (57344, &[(0x80, 0x8e, 2048, 4096)]),
        ];
        for (sector, entries) in records {
            for (i, (boot, kind, start, size)) in (0..).zip(entries) {
                let mut e = [0; 16];
                (e[0], e[4]) = (*boot, *kind);
                e[8..12].copy_from_slice(&start.to_le_bytes());
                e[12..].copy_from_slice(&size.to_le_bytes());
                f.write_all_at(&e, sector * 512 + 446 + i * 16).unwrap();
            }
            f.write_all_at(&[0x55, 0xaa], sector * 512 + 510).unwrap();
        }
        Self(path)
    }

    /// Whether sfdisk succeeds, and what it says.
    fn run(&self, args: &[&str], script: &str) -> (bool, String) {
        let args = args.iter().map(|a| match *a {
            "DISK" => self.0.as_os_str(),
            other => other.as_ref(),
        });
        let mut child = Command::new(env!("CARGO_BIN_EXE_sfdisk"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A refusal may come before the script is read.
        let _ = child.stdin.take().unwrap().write_all(script.as_bytes());
        let done = child.wait_with_output().unwrap();
        let text = [done.stdout, done.stderr].concat();
        (done.status.success(), String::from_utf8(text).unwrap())
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

#[test]
fn free_areas_and_the_check_count_logical_partitions() {
    let disk = Disk::new("show");
    let (_, free) = disk.run(&["-F", "DISK"], "");
    assert!(
        free.ends_with("Start    End Sectors Size\n65536 131071   65536  32M\n"),
        "{free}"
    );
    let (_, check) = disk.run(&["-V", "DISK"], "");
    let expected = "No errors detected.\nRemaining 73725 unallocated 512-byte sectors.\n";
    assert!(check.ends_with(expected), "{check}");
}

/// The numbers and the sizes that a dump names.
fn sizes(dump: &str) -> Vec<(String, u32)> {
    let lines = dump.lines().filter(|l| l.contains("start="));
    lines
        .map(|l| {
            let (node, rest) = l.split_once(" : ").unwrap();
            let size = rest.split("size=").nth(1).unwrap();
            let size = size.split(',').next().unwrap().trim().parse().unwrap();
            (node.rsplit('p').next().unwrap().into(), size)
        })
        .collect()
}

#[test]
fn a_dump_is_restored_and_changed() {
    let disk = Disk::new("change");
    let before = fs::read(&disk.0).unwrap();
    let (_, dump) = disk.run(&["-d", "DISK"], "");
    // The same table, written over an empty disk, is the same chain.
    fs::write(&disk.0, vec![0; 64 << 20]).unwrap();
    let (ok, text) = disk.run(&["-q", "DISK"], &dump);
    assert!(ok, "{text}");
    let same = disk.run(&["-d", "DISK"], "").1;
    assert_eq!(same, dump);
    for (args, script, expected) in [
        (&["-qa", "DISK"][..], ",1M\n", "20480 108544 10240 20480 4096 2048"),
        (&["-qN", "6", "DISK"], "size=8192\n", "20480 108544 10240 8192 4096"),
        (&["-q", "--delete", "DISK", "6"], "", "20480 108544 10240 4096"),
        (&["-q", "--delete", "DISK", "5"], "", "20480 108544 20480 4096"),
        // The numbers are those that the disk has now, whatever their order. sfdisk 2.41.5
        // deletes 5 and 7 here, since 6 becomes 5 and 7 becomes 6 on the way.
        (&["-q", "--delete", "DISK", "5", "6"], "", "20480 108544 4096"),
        (&["-q", "--delete", "DISK", "6", "5"], "", "20480 108544 4096"),
    ] {
        fs::write(&disk.0, &before).unwrap();
        let (ok, text) = disk.run(args, script);
        assert!(ok, "{args:?}: {text}");
        let now = sizes(&disk.run(&["-d", "DISK"], "").1);
        let now: Vec<_> = now.iter().map(|(_, s)| s.to_string()).collect();
        assert_eq!(now.join(" "), expected, "{args:?}");
    }
}

/// The superblock of a RAID member that ends with the disk is where one of the whole disk
/// would be. sfdisk 2.41.5 takes it for that, and removes it.
#[test]
fn what_lies_in_a_partition_is_not_removed_with_the_signatures_of_the_disk() {
    let disk = Disk::new("raid");
    let file = File::options()
        .read(true)
        .write(true)
        .open(&disk.0)
        .unwrap();
    let at = (64 << 20) - (64 << 10);
    let words = |at: u64, words: &[u32]| {
        let bytes: Vec<_> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        file.write_all_at(&bytes, at).unwrap();
    };
    words(
        at,
        &[0xa92b_4efc, 0, 90, 0, 0, 1, 1, 1, 1024, 2, 2, 0, 0, 2, 3, 4],
    );
    let there = || {
        let mut magic = [0; 4];
        file.read_exact_at(&mut magic, at).unwrap();
        u32::from_le_bytes(magic) == 0xa92b_4efc
    };
    let always = |args: &[&str], script| {
        let args = [&["-q", "--wipe", "always", "DISK"], args].concat();
        let (ok, text) = disk.run(&args, script);
        assert!(ok, "{args:?}: {text}");
    };
    always(&["-N", "1"], "size=8192\n");
    always(&["-a"], ",1M\n");
    assert!(there());
    // A new table holds nothing of the old one.
    always(&[], "2048,2048\n");
    assert!(!there());
}

/// A chain that ends in a record without a signature is shown, and it can be
/// replaced, and nothing else.
#[test]
fn a_damaged_chain_is_not_changed() {
    let disk = Disk::new("damaged");
    let file = File::options().write(true).open(&disk.0).unwrap();
    file.write_all_at(&[0, 0], 57344 * 512 + 510).unwrap();
    let before = fs::read(&disk.0).unwrap();
    for (args, script) in [
        (&["--append", "DISK"][..], ",1M\n"),
        (&["-N", "1", "DISK"], "size=8192\n"),
        (&["--delete", "DISK", "5"], ""),
        (&["--activate", "DISK", "5"], ""),
        (&["--disk-id", "DISK", "0x1"], ""),
        (&["--part-type", "DISK", "5", "82"], ""),
        (&["--reorder", "DISK"], ""),
    ] {
        let (ok, text) = disk.run(args, script);
        assert!(!ok && text.contains("are damaged"), "{args:?}: {text}");
        assert!(fs::read(&disk.0).unwrap() == before, "{args:?}");
    }
    let (ok, text) = disk.run(&["-q", "DISK"], "2048,20480\n22528,,5\n");
    assert!(ok, "{text}");
    let (_, dump) = disk.run(&["-d", "DISK"], "");
    assert_eq!(dump.matches("start=").count(), 2, "{dump}");
}
