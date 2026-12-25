#![forbid(unsafe_code)]
use bu_fat::{
    make::{self, Contents, Layout, Settings},
    stamp::Stamp,
};
use std::{
    collections::BTreeSet,
    io::{Read, Result, Seek, SeekFrom},
};
fn main() -> Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open("disk")?;
    f.set_len(4 << 20)?;

    let set = Settings {
        width: Some(32),
        sectors_per_cluster: Some(1),
        ..Settings::default()
    };
    let mut layout = Layout::new(4 << 20, 4 << 20, &set).expect("room for the tables");
    layout.finish(4 << 20, &set).expect("room for the clusters");
    let contents = Contents {
        label: Some(*b"MEDIA      "),
        id: 0xabcd1234,
        stamp: Stamp::utc(0),
        hidden: 0,
        message: make::MESSAGE,
        table: false,
    };
    make::make(&mut f, 0, &layout, &contents, &BTreeSet::new())?;
    let mut boot = [0; 512];
    f.rewind()?;
    f.read_exact(&mut boot)?;
    assert_eq!(&boot[67..71], &0xabcd1234u32.to_le_bytes());
    let mut copy = [0; 512];
    f.seek(SeekFrom::Start(6 * 512))?;
    f.read_exact(&mut copy)?;
    assert_eq!(boot, copy);
    let len = u32::from_le_bytes(boot[36..40].try_into().unwrap()) as u64;
    for pos in [32, 32 + len] {
        f.seek(SeekFrom::Start(pos * 512))?;
        f.read_exact(&mut copy)?;
        assert_eq!(&copy[8..12], &0x0ffffff8u32.to_le_bytes());
    }
    f.seek(SeekFrom::Start((32 + 2 * len) * 512))?;
    f.read_exact(&mut copy)?;
    assert_eq!(&copy[..12], b"MEDIA      \x08");

    Ok(())
}
