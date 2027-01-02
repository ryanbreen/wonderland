//! A copy skips the holes of a file without reading them, and every byte stays at its place.
use bu_copy::{Engine, Options, Sparse};
use std::{fs, os::unix::fs::FileExt};

#[test]
fn data_between_holes_stay_at_their_places() {
    let dir = std::env::temp_dir().join(format!("bu-copy-holes-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let (source, dest) = (dir.join("source"), dir.join("dest"));
    // Data at the start of a block, within one, over the end of a piece that is read, zeros that
    // were written, and nothing or a last byte behind the last hole.
    let parts: [(&[u8], u64); 5] = [
        (b"first", 0),
        (b"within", (1 << 20) + 1234),
        (&[7; 9000], (3 << 20) + (1 << 16) - 4096),
        (&[0; 70_000], 5 << 20),
        (b"late", 6 << 20),
    ];
    for size in [(7 << 20) + 11, (6 << 20) + 4] {
        for from in 0..parts.len() {
            let file = fs::File::create(&source).unwrap();
            for (data, at) in &parts[from..] {
                file.write_all_at(data, *at).unwrap();
            }
            file.set_len(size).unwrap();
            for sparse in [Sparse::Auto, Sparse::Always] {
                let options = Options {
                    sparse,
                    ..Options::default()
                };
                Engine::new(options).run(&source, &dest, |_| Ok(true)).unwrap();
                assert!(fs::read(&source).unwrap() == fs::read(&dest).unwrap(), "{size} {from}");
            }
        }
    }
    fs::remove_dir_all(&dir).unwrap();
}
