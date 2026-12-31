#![forbid(unsafe_code)]
use std::io::{Result, Seek, SeekFrom, Write};
fn main() -> Result<()> {
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .read(true)
        .write(true)
        .open("disk")?;
    f.set_len(4 << 20)?;

    use bu_part::{Partition, Scheme, Table};
    let mut table = Table::new(8192, Scheme::Gpt, 512)?;
    table.slots[0] = Some(Partition {
        start: 2048,
        size: 2048,
        boot: false,
        name: "Volume".into(),
        attributes: 0,
        kind: "0FC63DAF-8483-4772-8E79-3D69D8477DE4".into(),
        uuid: bu_part::random()?,
        entry: None,
    });
    table.save(&mut f)?;
    let mut loaded = Table::load(&mut f)?.unwrap();
    assert_eq!(loaded.slots[0].as_ref().unwrap().name, "Volume");
    // The first copy makes the second one good, and the other way around.
    for (sector, at) in [(8191, 56), (1, 56), (2, 4), (8191, 24)] {
        f.seek(SeekFrom::Start(sector * 512 + at))?;
        f.write_all(b"X")?;
        loaded = Table::load(&mut f)?.unwrap();
        assert_eq!(loaded.notes.len(), 1);
        assert_eq!(loaded.slots[0].as_ref().unwrap().name, "Volume");
        loaded.save(&mut f)?;
        assert!(Table::load(&mut f)?.unwrap().notes.is_empty());
    }
    // A disk that has grown keeps its table, which can have the new sectors.
    f.set_len(8 << 20)?;
    loaded = Table::load(&mut f)?.unwrap();
    assert!(loaded.displaced && loaded.last == 8158 && loaded.save(&mut f).is_err());
    loaded.grow(16384);
    assert_eq!(loaded.last, 16350);
    loaded.save(&mut f)?;
    assert!(Table::load(&mut f)?.unwrap().notes.is_empty());
    // Both copies are damaged.
    for sector in [1, 16383] {
        f.seek(SeekFrom::Start(sector * 512 + 56))?;
        f.write_all(b"X")?;
    }
    assert!(Table::load(&mut f).is_err() || Table::load(&mut f)?.is_some_and(|t| !t.is_gpt()));

    Ok(())
}
