//! The decoder reads each recording to its last byte, and finds the files that were there.
use bu_rsync::explain::{batch, explain, Explained};
use bu_rsync::record::Recording;
use std::path::Path;

/// The name of a recording, how rsync ended, and the mode, size, time, and name of each thing in the source.
type Note<'a> = (&'a str, i32, Vec<(u32, i64, i64, String)>);

fn notes(text: &str) -> Vec<Note<'_>> {
    text.split("\n\n")
        .map(|part| {
            let mut lines = part.lines();
            let name = lines.next().expect("a name");
            let _command = lines.next();
            let status = lines.next().and_then(|line| line.strip_prefix("exit ")).expect("a status");
            let things = lines.flat_map(|line| {
                let words: Vec<&str> = line.splitn(4, ' ').collect();
                let number = |i: usize| words[i].parse().expect("a number");
                let (mode, size, time) = (u32::from_str_radix(words[0], 8).expect("a mode"), number(1), number(2));
                let names = match words[3].strip_suffix('}').and_then(|name| name.split_once("{0..")) {
                    Some((folder, last)) => (0..=last.parse::<u32>().expect("a number")).map(|n| format!("{folder}{n}")).collect(),
                    None => vec![words[3].to_owned()],
                };
                names.into_iter().map(move |name| (mode, size, time, name))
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

/// When each list comes (E27, E46). Each side got what the other one said only when it had nothing more to say itself.
#[test]
fn lists_wait_for_each_other() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recordings");
    // What was said, in the order in which it went through the relay.
    let order = |name: &str| {
        let recording = Recording::read(&std::fs::read(folder.join(name).with_extension("rec")).expect("a recording")).expect("a recording");
        let mut said: Vec<_> = explain(&recording).lines.into_iter().map(|line| {
            let mut before = 0;
            let piece = recording.pieces.iter().position(|piece| {
                before += if piece.0 == line.client { piece.2.len() } else { 0 };
                before > line.at
            });
            (piece.expect("a piece"), line)
        }).collect();
        said.sort_by_key(|(piece, line)| (*piece, line.at));
        said.into_iter().map(|(_, line)| (line.client, line.what)).collect::<Vec<_>>()
    };
    let place = |said: &[(bool, String)], client: bool, start: &str| {
        said.iter().position(|(who, what)| *who == client && what.starts_with(start)).unwrap_or_else(|| panic!("{start}"))
    };
    let dones = |said: &[(bool, String)]| said.iter().filter(|(client, what)| *client && what == "done").count();

    let said = order("parts-asked");
    let list = |number: u8, name: &str| place(&said, false, &format!("the list of folder {number} \"{name}\""));
    // The client is at the first list. Behind it are 2 entries, 902, and then 1,000.
    let first = said.iter().rposition(|(client, what)| *client && what.starts_with("end of the filter rules")).expect("rules");
    assert!(first < list(1, "a") && list(3, "c") < place(&said, true, "file"));
    // It has ended that one, and is at the list of a. Behind that are 998, 999, and then 1,000.
    let heard = place(&said, true, "done");
    assert!(heard < list(4, "d") && list(5, "e") < place(&said, false, "file"), "{said:?}");
    // Not the files of a, but one of b makes room for the next list, although the one of a has no end yet.
    let of_b = said.iter().position(|(client, what)| *client && what.contains("\"b/0\"")).expect("a request");
    let sent = said.iter().position(|(client, what)| !*client && what.contains("\"a/1\"")).expect("a file");
    assert!(of_b < list(6, "f") && sent < list(6, "f") && dones(&said[..list(6, "f")]) == 1, "{said:?}");

    let said = order("parts-ended");
    let list = |number: u8, name: &str| place(&said, false, &format!("the list of folder {number} \"{name}\""));
    // The list of a has 1,000 entries, and the client has nothing to ask for. It ends each list only when it has the next one.
    assert!(place(&said, true, "done") > list(1, "a"));
    assert!(dones(&said[..list(2, "b")]) == 1, "{said:?}");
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
