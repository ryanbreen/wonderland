use super::*;
#[test]
fn sizes_are_at_most_an_offset() {
    let size = |text: &str| size(Some(OsStr::new(text)));
    assert_eq!(size("1.5K"), Some(1536));
    assert_eq!(size("8EiB"), None);
    assert_eq!(size("-1"), None);
}
#[test]
fn a_filled_range_keeps_its_data() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("fill-{}", std::process::id()));
    let file = File::options().read(true).write(true).create_new(true).open(&path)?;
    std::fs::remove_file(path)?;
    file.write_all_at(&[b'x'; 6], 0)?;
    fill(&file, 1, 4, 512)?;
    fill(&file, 3, 1500, 512)?;
    let mut data = vec![1; 1500];
    file.read_exact_at(&mut data, 0)?;
    assert_eq!(file.metadata()?.len(), 1500);
    assert!(data[..6] == *b"xxxxxx" && data[6..].iter().all(|&b| b == 0));
    // Two bytes on either side of a boundary take both blocks.
    file.set_len(0)?;
    file.set_len(8192)?;
    fill(&file, 4095, 4097, 4096)?;
    assert!(file.metadata()?.blocks() * 512 >= 8192);
    Ok(())
}
#[test]
fn dig_stays_in_its_range_and_is_coalesced() {
    let mut data = vec![0; 29];
    data[12] = 1;
    // These are no zeros, but out of the range.
    (data[0], data[27]) = (1, 1);
    let mut punches = Vec::new();
    dig(
        &mut io::Cursor::new(data),
        1,
        27,
        4,
        |pos, hole| Ok(Some(if hole { 29 } else { pos })),
        |start, len| {
            punches.push((start, len));
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(punches, [(1, 11), (16, 11)]);
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[test]
fn dig_skips_existing_holes() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!("dig-{}", std::process::id()));
    let mut file = File::create_new(&path)?;
    std::fs::remove_file(path)?;
    let block = file.metadata()?.blksize();
    file.seek(SeekFrom::Start(4 * block))?;
    file.write_all(&vec![0; block as usize])?;
    file.set_len(10 * block)?;
    let mut punches = Vec::new();
    dig(
        &mut &file,
        0,
        10 * block,
        block,
        |at, hole| seek_extent(&file, at, hole),
        |start, len| {
            punches.push((start, len));
            Ok(())
        },
    )?;
    assert_eq!(punches, [(4 * block, block)]);
    Ok(())
}
