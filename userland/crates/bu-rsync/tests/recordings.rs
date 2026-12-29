//! The decoder reads each recording to its last byte, and finds the files that were there.
use bu_rsync::explain::{batch, explain, Explained};
use bu_rsync::record::Recording;
use std::path::Path;

/// The name of a recording, how rsync ended, and the mode, size, time, and name of each thing in the source.
type Note<'a> = (&'a str, i32, Vec<(u32, i64, i64, &'a str)>);

fn notes(text: &str) -> Vec<Note<'_>> {
    text.split("\n\n")
        .map(|part| {
            let mut lines = part.lines();
            let name = lines.next().expect("a name");
            let _command = lines.next();
            let status = lines.next().and_then(|line| line.strip_prefix("exit ")).expect("a status");
            let things = lines.map(|line| {
                let words: Vec<&str> = line.splitn(4, ' ').collect();
                let number = |i: usize| words[i].parse().expect("a number");
                (u32::from_str_radix(words[0], 8).expect("a mode"), number(1), number(2), words[3])
            });
            (name, status.parse().expect("a status"), things.collect())
        })
        .collect()
}

fn read(folder: &Path, name: &str) -> Explained {
    if let Ok(bytes) = std::fs::read(folder.join(name).with_extension("batch")) {
        return batch(&bytes);
    }
    let bytes = std::fs::read(folder.join(name).with_extension("rec")).expect("a recording");
    explain(&Recording::read(&bytes).unwrap_or_else(|fault| panic!("{name}: {fault:?}")))
}

#[test]
fn every_recording_is_read_to_its_end() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
    let text = std::fs::read_to_string(folder.join("contents.txt")).expect("the notes");
    let notes = notes(&text);
    assert!(notes.len() > 60);
    let (mut sent, mut proven) = (0, 0);
    for (name, status, things) in &notes {
        let it = read(&folder, name);
        assert!(it.fault.is_none(), "{name}: {:?}", it.fault);
        let entries: Vec<_> = it.lists.iter().flat_map(|list| &list.entries).collect();
        let old = it.agreed.as_ref().is_some_and(|a| a.protocol < 30);
        for e in &entries {
            let found = things.iter().find(|thing| thing.3.as_bytes() == e.name);
            let (mode, size, time, _) = found.unwrap_or_else(|| panic!("{name}: {:?} was not there", String::from_utf8_lossy(&e.name)));
            // Up to protocol 29 a time has 32 bits and no sign.
            let time = if old { i64::from(*time as u32) } else { *time };
            assert_eq!((e.mode, e.size, e.time), (*mode, *size, time), "{name}: {}", String::from_utf8_lossy(&e.name));
        }
        if *name == "batch-only" {
            let bytes = std::fs::read(folder.join("batch-only.rec")).expect("a recording");
            let said = explain(&Recording::read(&bytes).expect("a recording"));
            assert!(said.fault.is_none() && said.sent.is_empty(), "{:?}", said.fault);
        }
        let some = ["rules-", "names-from", "relative", "daemon-list", "daemon-refused", "daemon-unknown", "linked-devices"];
        if !some.iter().any(|start| name.starts_with(start)) {
            assert_eq!(entries.len(), things.len(), "{name}");
        }
        let wrong = it.sent.iter().filter(|sent| sent.proven == Some(false)).count();
        assert_eq!(wrong, 0, "{name}: wrong sums");
        assert_eq!(*status, match *name { "vanished" => 24, "warned" => 25, "daemon-refused" | "daemon-unknown" => 5, _ => 0 }, "{name}");
        sent += it.sent.len();
        proven += it.sent.iter().filter(|sent| sent.proven == Some(true)).count();
    }
    // The sums of files that came without blocks of an old one, where this crate has the kind of sum.
    assert!(sent > 200 && proven > 150, "{sent} files, {proven} proven");
}

/// "The same major number" is that of the last device, whatever links to files came since.
#[test]
fn a_link_to_a_file_does_not_change_the_last_device() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
    for name in ["linked-devices-30", "linked-devices-32"] {
        let it = read(&folder, name);
        let numbers: Vec<_> = it.lists[0].entries.iter().filter(|e| e.mode & 0o170000 != 0o100000)
            .map(|e| (String::from_utf8_lossy(&e.name).into_owned(), e.device)).collect();
        let wanted = [
            ("disk", (7, 1)), ("disk2", (7, 1)), ("disk3", (7, 2)), ("tape", (9, 1)), ("tape2", (9, 3)), ("zero", (0, 5)),
        ];
        assert_eq!(numbers, wanted.map(|(name, number)| (name.to_string(), number)), "{name}");
    }
}

/// Bytes that are missing or changed give a fault, or another reading, and never a panic.
#[test]
fn spoiled_recordings_are_no_danger() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
    for name in ["changed-27", "changed-32", "xattrs", "acls", "hard-links-28", "packed-zlib", "packed-lz4", "packed-zstd", "daemon-password", "batch-27", "batch-owned"] {
        let end = if name.starts_with("batch") { "batch" } else { "rec" };
        let bytes = std::fs::read(folder.join(name).with_extension(end)).expect("a recording");
        let mut n = 12345_u32;
        for _ in 0..400 {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let at = n as usize / 7 % bytes.len();
            let mut spoiled = bytes.clone();
            match n >> 30 {
                0 => spoiled.truncate(at),
                1 => drop(spoiled.remove(at)),
                _ => spoiled[at] ^= (n >> 8) as u8,
            }
            if name.starts_with("batch") {
                let _ = batch(&spoiled);
            } else if let Ok(recording) = Recording::read(&spoiled) {
                let _ = explain(&recording);
            }
        }
    }
}
