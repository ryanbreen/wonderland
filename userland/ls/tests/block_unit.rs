//! The suite's `kibibytes` golden accepts any block count, because file
//! systems allocate differently. This checks the unit: the reference prints 4
//! for `-sk` and 8 for `-s --block-size=512` on that case's file.
use std::{fs, io::Write, os::unix::fs::MetadataExt, path::Path, process::Command};

fn blocks(dir: &Path, options: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_ls"))
        .args(options)
        .arg("big")
        .current_dir(dir)
        .env("LS_BLOCK_SIZE", "human-readable")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    text.strip_suffix(" big\n").unwrap().into()
}

#[test]
fn k_counts_kibibytes() {
    let dir = std::env::temp_dir().join(format!("ls-block-unit-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut file = fs::File::create(dir.join("big")).unwrap();
    file.write_all(&[b'x'; 1536]).unwrap();
    // Some file systems allocate blocks only when they write the data out.
    file.sync_all().unwrap();
    let sectors = file.metadata().unwrap().blocks();
    let counts = [
        blocks(&dir, &["-sk"]),
        blocks(&dir, &["-s", "--block-size=512"]),
        // Another option for the unit goes before -k in any order.
        blocks(&dir, &["-s", "--block-size=512", "-k"]),
    ];
    fs::remove_dir_all(&dir).unwrap();
    assert!(sectors > 1);
    let expected = [sectors.div_ceil(2), sectors, sectors];
    assert_eq!(counts, expected.map(|count| count.to_string()));
}
