//! What a change does when the disk has something that the user has not seen.
use bu_part::{Partition, Scheme, Table};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const DATA: &str = "0FC63DAF-8483-4772-8E79-3D69D8477DE4";

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("parted-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
    fn image(&self, bytes: &[u8]) -> PathBuf {
        let path = self.0.join("disk");
        fs::write(&path, bytes).unwrap();
        path
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn parted(args: &[&str], disk: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_parted"));
    command.args(args).arg(disk).stdin(Stdio::null());
    command
}

fn starts(path: &Path) -> Vec<usize> {
    let table = Table::load(&mut File::open(path).unwrap()).unwrap().unwrap();
    table.parts().map(|(_, p)| p.start).collect()
}

fn text(output: &Output) -> String {
    [&output.stdout[..], &output.stderr[..]].map(String::from_utf8_lossy).concat()
}

/// Another program changes the disk between two commands of this one: under the same name, or
/// under another name of the same file.
#[test]
fn a_table_that_has_changed_since_is_shown_and_not_written_over() {
    let dir = Dir::new("changed");
    for (name, command) in [("disk", "rm 1\n"), ("link", "rm 1\n"), ("link", "mklabel gpt\n")] {
        let disk = dir.image(&[0; 1 << 20]);
        let other = dir.0.join(name);
        if name != "disk" {
            fs::hard_link(&disk, &other).unwrap();
        }
        let made = parted(&["-s", "-a", "none"], &disk).args(["mklabel", "gpt", "mkpart", "a", "100s", "199s"]).status();
        assert!(made.unwrap().success());

        let mut child = parted(&[], &disk).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(b"unit s\nprint\n").unwrap();
        // The prompt after the table tells that it was read.
        let mut out = child.stdout.take().unwrap();
        let (mut seen, mut byte) = (Vec::new(), [0]);
        while seen.windows(8).filter(|w| *w == b"(parted)").count() < 3 {
            assert_eq!(out.read(&mut byte).unwrap(), 1);
            seen.push(byte[0]);
        }
        let added = parted(&["-s", "-a", "none"], &other).args(["mkpart", "b", "300s", "399s"]).status();
        assert!(added.unwrap().success());
        let theirs = fs::read(&disk).unwrap();
        input.write_all(command.as_bytes()).unwrap();
        input.write_all(b"rm 2\n").unwrap();
        drop(input);
        let mut rest = String::new();
        out.read_to_string(&mut rest).unwrap();
        let mut said = String::new();
        child.stderr.take().unwrap().read_to_string(&mut said).unwrap();
        assert_eq!(child.wait().unwrap().code(), Some(1), "{said}");
        assert!(said.contains("Another program has changed the table"), "{said}");
        assert!(rest.contains(" 2      300s   399s"), "{rest}");
        assert!(fs::read(&disk).unwrap() == theirs);
        fs::remove_file(&disk).unwrap();
        let _ = fs::remove_file(&other);
    }
}

/// Bytes that no one here can explain are at the end of the disk.
#[test]
fn a_new_table_asks_before_it_replaces_what_it_cannot_explain() {
    let dir = Dir::new("noise");
    let mut old = vec![0; 1 << 18];
    let end = old.len() - 600;
    old[end..end + 5].copy_from_slice(b"noise");
    let disk = dir.image(&old);
    let done = parted(&[], &disk).args(["mklabel", "gpt"]).output().unwrap();
    assert_eq!(done.status.code(), Some(1));
    assert!(text(&done).contains("will be destroyed"), "{}", text(&done));
    assert!(fs::read(&disk).unwrap() == old);
}

/// A partition that begins behind the MBR and ends with the disk, and all of it has contents.
#[test]
fn a_new_table_leaves_what_the_old_partitions_had() {
    let dir = Dir::new("inside");
    let mut old = vec![0xa5; 1 << 18];
    old[..512].fill(0);
    old[450] = 0x83;
    old[454] = 1;
    old[458..460].copy_from_slice(&511_u16.to_le_bytes());
    old[510..512].copy_from_slice(&[85, 170]);
    let disk = dir.image(&old);
    assert!(parted(&["-s"], &disk).args(["mklabel", "msdos"]).status().unwrap().success());
    let new = fs::read(&disk).unwrap();
    assert!(new[446..510].iter().all(|b| *b == 0) && new[512..] == old[512..]);
}

/// The disk is longer than its table says, and the power goes while a change is written. The
/// other copy of the table is not at the end of the disk then.
#[test]
fn a_disk_that_has_grown_keeps_a_table_through_every_write() {
    let dir = Dir::new("grown");
    let disk = dir.image(&[0; 1 << 18]);
    let mut table = Table::new(512, Scheme::Gpt, 512).unwrap();
    table.slots[0] = Some(Partition {
        start: 40,
        size: 100,
        kind: DATA.into(),
        boot: false,
        uuid: bu_uuid::Uuid([1; 16]),
        name: String::new(),
        attributes: 0,
        entry: None,
    });
    table.save(&mut File::options().read(true).write(true).open(&disk).unwrap()).unwrap();
    File::options().write(true).open(&disk).unwrap().set_len(320 << 10).unwrap();
    let old = fs::read(&disk).unwrap();
    assert!(parted(&["-s"], &disk).args(["name", "1", "new"]).status().unwrap().success());
    let new = fs::read(&disk).unwrap();
    let changed = |range: std::ops::Range<usize>| old[range.clone()] != new[range];
    // The entries and the header of the second copy stay where they were.
    assert!(changed(479 * 512..512 * 512) && !changed(512 * 512..640 * 512));
    for copy in [[2, 32], [479, 32], [511, 1]] {
        // One of the parts is only half written. The first header is one sector, which a disk
        // writes as a whole, and it leads to the other copy.
        let mut disk_now = new.clone();
        disk_now[(copy[0] * 512 + 20)..(copy[0] + copy[1]) * 512].fill(0xa5);
        fs::write(&disk, &disk_now).unwrap();
        assert_eq!(starts(&disk), [40], "{copy:?}");
        let shown = parted(&["-s", "-m"], &disk).args(["unit", "s", "print"]).output().unwrap();
        assert!(text(&shown).contains("1:40s:139s:100s::new:;"), "{copy:?}: {}", text(&shown));
    }
}
